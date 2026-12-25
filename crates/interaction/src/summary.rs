// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent interfaces that say plainly what is
// happening for its clients. If your team needs expertise in status design
// for long-running automated work then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The one-line state of a conversation (SL-SPEC-004 7.3, IM-7).
//!
//! The state has independent dimensions (lifecycle, conclusion, attention,
//! connection); the summary derives one short text from them, the same in
//! every surface. A lost connection is never a failure (IM-8), and a
//! fraction is never invented (VIS-6).

use serde::{Deserialize, Serialize};

use crate::snapshot::{Attention, Conclusion, Connection, Lifecycle, Snapshot, StepStatus};

/// What needs the person, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    None,
    Question,
    Approval,
    Gate,
    Uncertain,
}

/// The conversation's state, dimension by dimension, and its summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    /// One short text for a status line or a list row.
    pub text: String,
    /// An answer or a run is in progress.
    pub working: bool,
    pub need: Need,
    /// How many items wait for the person.
    pub waiting: usize,
    pub connection: Connection,
    /// The lifecycle of the conversation's latest run, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Lifecycle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<Conclusion>,
}

/// The summary of `snapshot`.
#[must_use]
pub fn summary(snapshot: &Snapshot) -> Summary {
    let latest = snapshot.runs.last();
    let active = snapshot.active_run();
    let working =
        snapshot.activity.working || active.is_some_and(|r| r.lifecycle == Lifecycle::Running);
    let need = match snapshot.attention.first() {
        None => Need::None,
        Some(Attention::Question { .. }) => Need::Question,
        Some(Attention::Approval { .. }) => Need::Approval,
        Some(Attention::Gate { .. }) => Need::Gate,
        Some(Attention::Uncertain { .. }) => Need::Uncertain,
    };
    let text = match (snapshot.connection, snapshot.attention.first()) {
        (Connection::Offline, _) if working => {
            "Computer offline; the work goes on there".to_string()
        }
        (Connection::Reconnecting, _) => "Reconnecting".to_string(),
        (_, Some(item)) => waiting_text(item),
        _ => doing_text(snapshot),
    };
    Summary {
        text,
        working,
        need,
        waiting: snapshot.attention.len(),
        connection: snapshot.connection,
        run: latest.map(|r| r.lifecycle),
        conclusion: latest.and_then(|r| r.conclusion),
    }
}

fn waiting_text(item: &Attention) -> String {
    match item {
        Attention::Approval { tool, .. } => format!("Waiting for your approval to run {tool}"),
        Attention::Question { .. } => "Waiting for your answer".to_string(),
        Attention::Gate { gate, .. } => format!("Waiting for your review: {gate}"),
        Attention::Uncertain { task, .. } => format!("Confirm whether {task} completed"),
    }
}

fn doing_text(snapshot: &Snapshot) -> String {
    if let Some(run) = snapshot.active_run() {
        return match run.lifecycle {
            Lifecycle::Paused => match run
                .steps
                .iter()
                .rev()
                .find(|s| s.status == StepStatus::Completed)
            {
                Some(done) => format!("Paused after {}", done.key.step),
                None => "Paused".to_string(),
            },
            _ => match run.current() {
                Some(step) if step.key.attempt > 1 => {
                    format!("Running {}, attempt {}", step.key.step, step.key.attempt)
                }
                Some(step) => format!("Running {}", step.key.step),
                None => "Running".to_string(),
            },
        };
    }
    if snapshot.activity.working {
        return match snapshot.activity.doing.as_deref() {
            Some("Thinking") => "Thinking".to_string(),
            Some("Writing") | None => "Writing".to_string(),
            Some(tool) => format!("Running {tool}"),
        };
    }
    match snapshot.runs.last() {
        Some(run) if run.conclusion == Some(Conclusion::Superseded) => match &run.continued_by {
            Some(next) => format!("Continued in run {next}"),
            None => "Continuing with the changed loop".to_string(),
        },
        Some(run) => match (run.conclusion, &run.reason) {
            (Some(Conclusion::Completed), _) => "Completed".to_string(),
            (Some(Conclusion::Cancelled), _) => "Cancelled".to_string(),
            (Some(Conclusion::Failed | Conclusion::Stopped), Some(reason)) => {
                format!("Stopped: {reason}")
            }
            (Some(Conclusion::Failed | Conclusion::Stopped), None) => "Stopped".to_string(),
            _ => "Ready".to_string(),
        },
        None if snapshot.messages.is_empty() => "New conversation".to_string(),
        None => "Ready".to_string(),
    }
}
