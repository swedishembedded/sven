// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for continuing long agent work
// after its definition changed for its clients. If your team needs expertise
// in resumable, verifiable agent workflows then you can procure our services
// by sending an email to info@swedishembedded.com.
//! What an edit of a loop may change while a run of it has not ended
//! (SL-SPEC-002 RUN-4, RUN-5): a task the run has started, whether it runs
//! or completed, keeps its definition. Its work goes on, is steered, or is a
//! new task or a new attempt; an edit that changes or removes it is refused
//! with its path. The tasks the run started are the ones its journal names a
//! step of, and those a continuation carried into it. A task runs until the
//! run went past it, its checks included (`sven_journal::task_states`).

use std::collections::{BTreeMap, BTreeSet};

use sven_journal::{Body, Entry, StepState};
use sven_sdk::harness_plan::HarnessPlan;

/// Where a task of the run stands, as an edit is refused for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::host) enum Started {
    Running,
    Completed,
}

/// The tasks run `run` has started, from `entries`, with the tasks carried
/// into it from earlier runs (completed there).
pub(in crate::host) fn started_tasks(
    plan: &HarnessPlan,
    entries: &[Entry],
    run: &str,
    carried: &BTreeSet<String>,
) -> BTreeMap<String, Started> {
    let mut started: BTreeMap<String, Started> = carried
        .iter()
        .map(|task| (task.clone(), Started::Completed))
        .collect();
    let Some(steps) = sven_journal::run_steps(entries, Some(run)) else {
        return started;
    };
    let tasks = sven_journal::task_states(&steps, |step| plan.task_of(step).map(str::to_string));
    for (task, status) in tasks {
        let now = match status.state {
            StepState::Completed | StepState::Failed => Started::Completed,
            StepState::Running | StepState::WaitingForPerson | StepState::Uncertain => {
                Started::Running
            }
        };
        // A carried task completed in an earlier run, whatever this one's
        // walk shows of it while it carries it.
        started.entry(task).or_insert(now);
    }
    started
}

/// Each started task the edit from `held` to `edited` changes or removes,
/// as `tasks.<name>: <why>`; empty when the edit may go ahead.
pub(super) fn refusals(
    held: &HarnessPlan,
    edited: &HarnessPlan,
    started: &BTreeMap<String, Started>,
) -> Vec<String> {
    started
        .iter()
        .filter(|(task, _)| edited.task_digests.get(*task) != held.task_digests.get(*task))
        .map(|(task, at)| match at {
            Started::Running => format!(
                "tasks.{task}: the task is running; steer it, change its goal or cancel it instead"
            ),
            Started::Completed => {
                format!("tasks.{task}: the task completed; add a new task or a new attempt instead")
            }
        })
        .collect()
}

/// The tasks a continuation carried into `run`, from its journal's
/// `run_continued`.
pub(in crate::host) fn carried_into(entries: &[Entry], run: &str) -> BTreeSet<String> {
    entries
        .iter()
        .filter_map(|entry| match &entry.body {
            Body::RunContinued {
                run: continued,
                carried,
                ..
            } if continued == run => Some(carried.iter().map(|c| c.task.clone())),
            _ => None,
        })
        .flatten()
        .collect()
}
