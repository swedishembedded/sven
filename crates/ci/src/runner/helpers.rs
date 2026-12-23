// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Utility functions: piped-input format detection, artifact writing and JSON
//! serialisation.

use anyhow::Context;
use sven_model::Message;
use sven_session_store::serialize_conversation_turn;

use crate::output::write_stderr;

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Return true if the markdown string looks like conversation-format output
/// (produced by `--output-format conversation`), containing recognised H2
/// section headings at line start.
///
/// This is used to detect when a prior sven run is piped into the next one so
/// the runner can parse the input as conversation history rather than as a
/// plain prompt.
pub(crate) fn is_conversation_format(s: &str) -> bool {
    s.lines().any(|line| {
        let t = line.trim_end();
        matches!(t, "## User" | "## Sven" | "## Tool" | "## Tool Result")
    })
}

/// Return true if the input looks like an NDJSON stream of ATIF `TraceStep`
/// objects: every non-empty line must start with `{`.
///
/// Used to detect when `--output-format jsonl` output from a prior sven run
/// is piped into the next instance - each line is a standalone `TraceStep`
/// JSON object (see [`atif::persist::read_steps_ndjson`]), not the whole
/// `Trajectory` document `--output-trace`/`--trace` write to a file.  We
/// inspect at most the first 10 non-empty lines to keep detection fast on
/// large streams.
pub(crate) fn is_jsonl_format(s: &str) -> bool {
    let mut checked = 0usize;
    for line in s.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if !t.starts_with('{') {
            return false;
        }
        checked += 1;
        if checked >= 10 {
            break;
        }
    }
    checked > 0
}

/// Whether piped input is a prior run's structured record: NDJSON trace steps
/// (`--output-format jsonl`) or a whole `Trajectory` document
/// (`--output-format json`).  Only the full runner reads these as history.
pub fn is_trace_input(s: &str) -> bool {
    is_jsonl_format(s) || is_json_summary_format(s)
}

/// Parse an NDJSON stream of ATIF `TraceStep` objects (as detected by
/// [`is_jsonl_format`] / produced by `--output-format jsonl`) into a message
/// history and any trailing pending user turn.
///
/// Mirrors the old `sven_session_store::parse_jsonl_full`'s `(history,
/// pending_user_input)` contract for the `ConversationRecord` format: if the
/// last step is a `User`-source step, it is treated as not yet answered and
/// stripped from `history` into `pending_user_input`; otherwise `history`
/// covers every step and there is no pending turn.
pub(crate) fn parse_jsonl_trace_steps(s: &str) -> anyhow::Result<(Vec<Message>, Option<String>)> {
    let steps = atif::persist::read_steps_ndjson(std::io::Cursor::new(s.as_bytes()))
        .context("parsing piped NDJSON trace steps")?;

    let (history_steps, pending): (&[atif::TraceStep], Option<String>) = match steps.last() {
        Some(step) if step.source == atif::StepOrigin::User => {
            let pending = step.message.as_text().unwrap_or("").to_string();
            (&steps[..steps.len() - 1], Some(pending))
        }
        _ => (&steps[..], None),
    };

    let history = sven_session_store::trace_session::steps_to_messages(history_steps);
    Ok((history, pending))
}

/// Return true if the input looks like the JSON output produced by
/// `--output-format json`: a single JSON object containing a `"steps"` array
/// (an ATIF `Trajectory` document).
///
/// Used to detect when the output of a prior `sven --output-format json` run
/// is piped into the next instance so we can reconstruct conversation history
/// from the trajectory's steps instead of treating the JSON as plain text.
pub(crate) fn is_json_summary_format(s: &str) -> bool {
    let trimmed = s.trim();
    if !trimmed.starts_with('{') {
        return false;
    }
    // Quick structural check before deserializing the full object.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        v.get("steps").and_then(|s| s.as_array()).is_some()
    } else {
        false
    }
}

/// Reconstruct a flat `Message` history from the JSON output produced by
/// `--output-format json`: a pretty-printed ATIF `Trajectory` document.
///
/// Delegates to [`sven_session_store::trace_session::steps_to_messages`] so the
/// reconstruction rules (system/copied-context steps skipped, tool calls
/// un-merged from their observations, reasoning never replayed) match every
/// other trace-consuming path in the runner.
pub(crate) fn parse_json_summary(s: &str) -> anyhow::Result<Vec<Message>> {
    let trajectory: atif::Trajectory = serde_json::from_str(s.trim())
        .context("parsing --output-format json output as an ATIF trajectory")?;
    Ok(sven_session_store::trace_session::steps_to_messages(
        &trajectory.steps,
    ))
}

// ── Artifacts ─────────────────────────────────────────────────────────────────

pub(super) fn write_step_artifact(dir: &std::path::Path, idx: usize, messages: &[Message]) {
    let path = dir.join(format!("{idx:02}-step.md"));

    let content = serialize_conversation_turn(messages);
    if let Err(e) = std::fs::write(&path, &content) {
        write_stderr(&format!(
            "[sven:warn] Could not write step artifact {}: {e}",
            path.display()
        ));
    }
}

pub(super) fn write_conversation_artifact(dir: &std::path::Path, messages: &[Message]) {
    let path = dir.join("conversation.md");
    let content = serialize_conversation_turn(messages);
    if let Err(e) = std::fs::write(&path, &content) {
        write_stderr(&format!(
            "[sven:warn] Could not write conversation artifact: {e}"
        ));
    }
}
