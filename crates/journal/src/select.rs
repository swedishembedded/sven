// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over agent records then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Finding entries by exact filters (CTX-3): by kind, thread, tool, run and
//! step, failure and position. No ranking and no semantic search: an entry
//! matches or it does not, so the same question always gets the same list.

use crate::body::{AttemptOutcome, Body, RunConclusion};
use crate::entry::Entry;

/// Which entries to select. Every field that is set must match; the default
/// selects every entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// The entry's kind, as `kind` spells it (`tool_result`, `message`, ...).
    pub kind: Option<String>,
    /// The thread the entry was written on (`main`, `agent-<handle>`, ...).
    pub thread: Option<String>,
    /// The tool a call, result or approval names.
    pub tool: Option<String>,
    /// The run a run, step, attempt, gate, verdict, fill or step thread entry
    /// belongs to.
    pub run: Option<String>,
    /// The step a step, attempt, gate, verdict, fill or step thread entry names.
    pub step: Option<String>,
    /// Only entries that record a failure: a failed tool result, an error
    /// flag, a failed attempt or gate, a failed or cancelled run, a refused
    /// command, a goal given up.
    pub errors: bool,
    /// Only entries after this number.
    pub after: Option<u64>,
}

impl Filter {
    /// Whether `entry` matches.
    #[must_use]
    pub fn matches(&self, entry: &Entry) -> bool {
        let same = |want: &Option<String>, have: Option<&str>| {
            want.as_deref().is_none_or(|want| have == Some(want))
        };
        self.after.is_none_or(|after| entry.seq > after)
            && same(&self.kind, Some(entry.body.kind()))
            && same(&self.thread, Some(&entry.thread))
            && same(&self.tool, tool(&entry.body))
            && same(&self.run, run_and_step(&entry.body).0)
            && same(&self.step, run_and_step(&entry.body).1)
            && (!self.errors || is_failure(&entry.body))
    }
}

/// The entries of `entries` that `filter` selects, in order.
#[must_use]
pub fn select<'a>(entries: &'a [Entry], filter: &Filter) -> Vec<&'a Entry> {
    entries.iter().filter(|e| filter.matches(e)).collect()
}

fn tool(body: &Body) -> Option<&str> {
    match body {
        Body::ToolCall { tool, .. }
        | Body::ToolResult { tool, .. }
        | Body::CommandOutput { tool, .. }
        | Body::ApprovalAsked { tool, .. } => Some(tool),
        _ => None,
    }
}

fn run_and_step(body: &Body) -> (Option<&str>, Option<&str>) {
    match body {
        Body::StepStarted { run, step, .. }
        | Body::AttemptEnded { run, step, .. }
        | Body::GateVerdict { run, step, .. } => (Some(run), Some(step)),
        Body::LoopVerdict { run, step, .. } => (Some(run), Some(step)),
        Body::ArtifactPublished { run, step, .. }
        | Body::LoopFilled { run, step, .. }
        | Body::ThreadOpened { run, step, .. } => (run.as_deref(), step.as_deref()),
        Body::RunStarted { run, .. }
        | Body::RunContinued { run, .. }
        | Body::RunProgress { run, .. }
        | Body::RunEnded { run, .. } => (Some(run), None),
        _ => (None, None),
    }
}

/// Whether `body` records a failure.
#[must_use]
pub fn is_failure(body: &Body) -> bool {
    match body {
        Body::ToolResult { is_error, .. } => *is_error,
        Body::DiagnosticFlag { .. } | Body::CommandRefused { .. } | Body::GoalGivenUp { .. } => {
            true
        }
        Body::AttemptEnded { outcome, .. } => *outcome == AttemptOutcome::Failed,
        Body::GateVerdict { passed, .. } => !passed,
        Body::RunEnded { conclusion, .. } => {
            matches!(conclusion, RunConclusion::Failed | RunConclusion::Cancelled)
        }
        _ => false,
    }
}
