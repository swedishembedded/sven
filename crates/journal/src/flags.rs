// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Which entries call for a `diagnostic_flag` (SL-SPEC-002 DIA-1): those that
//! can show a defect of the system, never a failure that belongs to the task.
//!
//! The journal derives these flags as it writes, after the entry they name,
//! so every writer gets them alike. Flags the fold writes from the event
//! stream itself (a session's error, lost events, a delegated agent that
//! failed) and the person's own report are written where they happen.

use sven_vocab::FailureOrigin;

use crate::body::{Body, Content, DiagnosticKind, RunConclusion};
use crate::entry::Entry;

/// The failure codes of a harness run that are the system's, not the
/// task's: the run could not do what its document asked for reasons the
/// document and its steps do not own. Any other code (a step that failed
/// its gate, a child that failed, a setting the document got wrong) belongs
/// to the task.
pub const SYSTEM_RUN_FAILURES: &[&str] = &[
    "internal",
    "publish_failed",
    "side_effect_failed",
    "exec_error",
    "turn_aborted",
    "unknown_step",
];

/// Characters of a failure's text a flag repeats; the entry it names keeps
/// the rest.
const DETAIL_CHARS: usize = 240;

/// The flag `entry` calls for, if it can show a defect:
///
/// - a failed tool result whose tool said the failure is not the task's
///   ([`FailureOrigin::System`]: a connector that failed, a recall of
///   something that should be there, a tool that crashed);
/// - a refused command;
/// - a run that failed with one of [`SYSTEM_RUN_FAILURES`].
///
/// A failed result its tool said nothing about (a command that exited
/// non-zero, a compile error, a refused permission) belongs to the task and
/// calls for none. The flag names `entry`.
#[must_use]
pub fn flag_for(entry: &Entry) -> Option<Body> {
    let (flag, detail) = match &entry.body {
        Body::ToolResult {
            tool,
            is_error: true,
            failure: Some(FailureOrigin::System),
            output,
            ..
        } => (
            DiagnosticKind::Error,
            format!(
                "tool `{tool}` failed for a reason the task does not own: {}",
                match output {
                    Content::Inline { text } => first_line(text),
                    _ => String::from("(its output is stored)"),
                }
            ),
        ),
        Body::CommandRefused {
            command, reason, ..
        } => (
            DiagnosticKind::Refused,
            format!("command `{command}` was refused: {reason}"),
        ),
        Body::RunEnded {
            run,
            conclusion: RunConclusion::Failed,
            reason: Some(reason),
            ..
        } if is_system_run_failure(reason) => (
            DiagnosticKind::Error,
            format!("run {run} failed: {}", first_line(reason)),
        ),
        _ => return None,
    };
    Some(Body::DiagnosticFlag {
        flag,
        detail,
        refs: vec![entry.id()],
    })
}

/// Whether a run's end `reason` (`<code>: <message>`) names a system code.
fn is_system_run_failure(reason: &str) -> bool {
    reason
        .split_once(':')
        .is_some_and(|(code, _)| SYSTEM_RUN_FAILURES.contains(&code.trim()))
}

fn first_line(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(DETAIL_CHARS)
        .collect()
}
