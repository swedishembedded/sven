// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing where a long agent run
// stands from its durable record, for its clients. If your team needs
// expertise in event-sourced views of agent work then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The state of each step of a run, from the journal alone (JNL-6).
//!
//! A run's steps are the plan's compiled step ids; a view that knows the
//! plan folds them into its own units (a task, a check). The projection reads
//! the entries one run wrote, in order, and keeps where each step last stood.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sven_vocab::HarnessEvent;

use crate::body::{AttemptOutcome, Body, RunConclusion};
use crate::entry::Entry;

/// Where one step of a run stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// It started and has not ended.
    Running,
    /// The run waits for a person's verdict at it (a person gate).
    WaitingForPerson,
    /// Its attempt completed.
    Completed,
    /// Its attempt failed.
    Failed,
    /// It has an effect outside the machine and was interrupted: the run
    /// waits for a person to decide what it did (RUN-6).
    Uncertain,
}

/// One step's state and the entry that last changed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepStatus {
    /// Where it stands.
    pub state: StepState,
    /// The number of the entry that last changed it: later is more recent.
    pub seq: u64,
}

/// The steps of one run, as its journal entries leave them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSteps {
    /// The run.
    pub run: String,
    /// Each step the run reached, by its compiled id.
    pub steps: BTreeMap<String, StepStatus>,
    /// How the run ended, once it has.
    pub ended: Option<RunConclusion>,
}

/// The steps of `run` in `entries`, or of the run started last when `run` is
/// `None`; `None` when the journal holds no such run.
#[must_use]
pub fn run_steps(entries: &[Entry], run: Option<&str>) -> Option<RunSteps> {
    let wanted = match run {
        Some(run) => run.to_string(),
        None => entries.iter().rev().find_map(|entry| match &entry.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })?,
    };
    let mut found = false;
    let mut out = RunSteps {
        run: wanted.clone(),
        steps: BTreeMap::new(),
        ended: None,
    };
    for entry in entries {
        let mut set = |step: &str, state| {
            out.steps.insert(
                step.to_string(),
                StepStatus {
                    state,
                    seq: entry.seq,
                },
            );
        };
        match &entry.body {
            Body::RunStarted { run, .. } if *run == wanted => found = true,
            Body::StepStarted { run, step, .. } if *run == wanted => {
                set(step, StepState::Running);
            }
            Body::AttemptEnded {
                run, step, outcome, ..
            } if *run == wanted => match outcome {
                AttemptOutcome::Completed => set(step, StepState::Completed),
                AttemptOutcome::Failed => set(step, StepState::Failed),
                AttemptOutcome::Retried | AttemptOutcome::Unknown => {
                    set(step, StepState::Running);
                }
            },
            Body::RunProgress {
                run,
                event: HarnessEvent::PersonAsked { step, .. },
            } if *run == wanted => set(step, StepState::WaitingForPerson),
            Body::RunProgress {
                run,
                event: HarnessEvent::TaskCarried { step, .. },
            } if *run == wanted => set(step, StepState::Completed),
            Body::RunProgress {
                run,
                event: HarnessEvent::Uncertain { step, .. },
            } if *run == wanted => set(step, StepState::Uncertain),
            Body::RunProgress {
                run,
                event: HarnessEvent::UncertainResolved { step, decision, .. },
            } if *run == wanted && *decision != sven_vocab::Resolution::Redo => {
                set(step, StepState::Completed);
            }
            Body::RunEnded {
                run, conclusion, ..
            } if *run == wanted => out.ended = Some(*conclusion),
            _ => {}
        }
    }
    found.then_some(out)
}
