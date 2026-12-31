// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that survive the
// machine they run on stopping, without doing anything twice, for its
// clients. If your team needs expertise in crash-safe agent execution then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a session had in flight, kept durably beside its conversation, so
//! whatever opens the session again knows what a stop cut off.
//!
//! One record per session (owner-only, replaced atomically): the turn being
//! answered and every tool call that started and has not finished, each by
//! its id, its tool, and whether running it again is safe
//! ([`sven_hsm::capability::is_retry_safe_tool`]: it only reads). A call is
//! noted as it starts and leaves the record when it finishes; the record goes
//! when the turn ends. Whatever is left when the session is opened again was
//! interrupted. Nothing is ever run again on its own: the model is told, call
//! by call, whether it may simply repeat one or must check first, and the
//! person is told what may have taken effect.
//!
//! Every surface keeps the same record: a `sven rc` host beside each kept
//! conversation (`<session>.inflight.json`), the full-screen UI and a
//! headless run beside the session's trajectory (`<file>.inflight`, which no
//! session listing reads as a trajectory).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sven_model::{Message, MessageContent};

/// The most calls one record keeps: more than a turn starts at once.
const MOST_CALLS: usize = 256;

/// What a cut-off call answers when it may have changed something.
pub const INTERRUPTED_CALL: &str = "interrupted: the agent's host stopped before this call \
finished; it may or may not have taken effect. Check before doing it again.";

/// What a cut-off call that only read answers: it may simply be run again.
pub const INTERRUPTED_SAFE_CALL: &str = "interrupted: the agent's host stopped before this \
call finished. It only reads and changed nothing, so it is safe to run again if its result is \
still needed.";

/// What a session had in flight.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlight {
    /// A turn was being answered: its model requests.
    #[serde(default)]
    pub turn: bool,
    #[serde(default)]
    pub calls: Vec<InFlightCall>,
}

/// One tool call that started and had not finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InFlightCall {
    pub call_id: String,
    /// Running it again changes nothing outside the run.
    pub retry_safe: bool,
    /// The tool it called, to name it to the person. Absent from a record an
    /// older sven wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

impl InFlight {
    /// The calls that may have taken effect.
    pub fn unsafe_calls(&self) -> impl Iterator<Item = &InFlightCall> {
        self.calls.iter().filter(|c| !c.retry_safe)
    }
}

/// The in-flight record of one session, in its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightRecord {
    file: PathBuf,
}

impl InFlightRecord {
    /// The record kept in `file`.
    #[must_use]
    pub fn at(file: impl Into<PathBuf>) -> Self {
        Self { file: file.into() }
    }

    /// The record of the session kept in `session_file` (a trajectory):
    /// `<session_file>.inflight`, beside it.
    #[must_use]
    pub fn beside(session_file: &Path) -> Self {
        let mut name = session_file.as_os_str().to_owned();
        name.push(".inflight");
        Self::at(PathBuf::from(name))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.file
    }

    fn read(&self) -> Option<InFlight> {
        let text = std::fs::read_to_string(&self.file).ok()?;
        serde_json::from_str(&text)
            .map_err(|e| {
                tracing::warn!(
                    "{}: an unreadable in-flight record ({:?}) is ignored",
                    self.file.display(),
                    e.classify()
                );
            })
            .ok()
    }

    fn write(&self, inflight: &InFlight) {
        let written = serde_json::to_string(inflight)
            .map_err(std::io::Error::from)
            .and_then(|text| {
                use std::io::Write;
                if let Some(parent) = self.file.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let mut file = sven_roots::AtomicFile::create_private(&self.file)?;
                file.write_all(text.as_bytes())?;
                file.commit(sven_roots::Durability::Durable)
            });
        if let Err(e) = written {
            tracing::warn!(
                "{}: could not keep what the session has in flight: {e}",
                self.file.display()
            );
        }
    }

    /// A turn starts.
    pub fn note_turn(&self) {
        self.write(&InFlight {
            turn: true,
            calls: Vec::new(),
        });
    }

    /// A call to `tool` starts.
    pub fn note_call_started(&self, call_id: &str, tool: &str) {
        let mut inflight = self.read().unwrap_or_default();
        if inflight.calls.len() >= MOST_CALLS || inflight.calls.iter().any(|c| c.call_id == call_id)
        {
            return;
        }
        inflight.calls.push(InFlightCall {
            call_id: call_id.to_string(),
            retry_safe: sven_hsm::capability::is_retry_safe_tool(tool),
            tool: Some(tool.to_string()),
        });
        self.write(&inflight);
    }

    /// A call finished (its result is in the kept conversation).
    pub fn note_call_finished(&self, call_id: &str) {
        let Some(mut inflight) = self.read() else {
            return;
        };
        let before = inflight.calls.len();
        inflight.calls.retain(|c| c.call_id != call_id);
        if inflight.calls.len() != before {
            self.write(&inflight);
        }
    }

    /// Nothing is in flight any more: the turn ended.
    pub fn note_settled(&self) {
        match std::fs::remove_file(&self.file) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("{}: not removed: {e}", self.file.display()),
        }
    }

    /// What the session had in flight when it stopped, taken: the next open
    /// finds nothing.
    #[must_use]
    pub fn take_interrupted(&self) -> Option<InFlight> {
        let inflight = self.read();
        self.note_settled();
        inflight.filter(|i| i.turn || !i.calls.is_empty())
    }
}

/// Gives each call of `history` the record names and that has no result
/// the interrupted result: [`INTERRUPTED_SAFE_CALL`] for one that only read,
/// [`INTERRUPTED_CALL`] otherwise. Answers the ids it closed. A call the
/// record names and `history` never kept is left to the warning
/// ([`interrupted_warning`]).
pub fn close_interrupted_calls(history: &mut Vec<Message>, interrupted: &InFlight) -> Vec<String> {
    let answered: std::collections::HashSet<String> = history
        .iter()
        .filter_map(|m| match &m.content {
            MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let kept: std::collections::HashSet<String> = history
        .iter()
        .filter_map(|m| match &m.content {
            MessageContent::ToolCall { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let mut closed = Vec::new();
    for call in &interrupted.calls {
        if kept.contains(&call.call_id) && !answered.contains(&call.call_id) {
            history.push(Message::tool_result(
                call.call_id.clone(),
                interrupted_result(call.retry_safe),
            ));
            closed.push(call.call_id.clone());
        }
    }
    closed
}

/// [`close_interrupted_calls`] for a trajectory: each call a step of
/// `steps` made, that the record names and that has no result in the
/// step's observation, gets the interrupted result there. A call that no step
/// names, because the session stopped between the start of the call and the
/// write of the reply that made it, gets a step of its own: the conversation
/// never leaves out a call that may have taken effect. Answers the ids it
/// closed.
pub fn close_interrupted_steps(
    steps: &mut Vec<atif::TraceStep>,
    interrupted: &InFlight,
) -> Vec<String> {
    let mut closed = Vec::new();
    let kept: std::collections::HashSet<String> = steps
        .iter()
        .flat_map(|step| step.tool_calls.iter().flatten())
        .map(|call| call.tool_call_id.clone())
        .collect();
    for step in steps.iter_mut() {
        let Some(calls) = &step.tool_calls else {
            continue;
        };
        let answered: std::collections::HashSet<String> = step
            .observation
            .iter()
            .flat_map(|o| o.results.iter())
            .filter_map(|r| r.source_call_id.clone())
            .collect();
        let cut_off: Vec<&InFlightCall> = interrupted
            .calls
            .iter()
            .filter(|c| {
                !answered.contains(&c.call_id) && calls.iter().any(|k| k.tool_call_id == c.call_id)
            })
            .collect();
        if cut_off.is_empty() {
            continue;
        }
        let observation = step.observation.get_or_insert_with(Default::default);
        for call in cut_off {
            observation.results.push(atif::ObservationEntry::for_call(
                call.call_id.clone(),
                interrupted_result(call.retry_safe),
            ));
            closed.push(call.call_id.clone());
        }
    }
    let unkept: Vec<&InFlightCall> = interrupted
        .calls
        .iter()
        .filter(|call| !kept.contains(&call.call_id))
        .collect();
    if !unkept.is_empty() {
        let next = steps.last().map_or(1, |step| step.step_id + 1);
        let mut step = atif::TraceStep::new(next, atif::StepOrigin::Agent, "");
        step.tool_calls = Some(
            unkept
                .iter()
                .map(|call| {
                    atif::ToolInvocation::new(
                        call.call_id.clone(),
                        call.tool.as_deref().unwrap_or("tool"),
                    )
                })
                .collect(),
        );
        let observation = step.observation.get_or_insert_with(Default::default);
        for call in unkept {
            observation.results.push(atif::ObservationEntry::for_call(
                call.call_id.clone(),
                interrupted_result(call.retry_safe),
            ));
            closed.push(call.call_id.clone());
        }
        steps.push(step);
    }
    closed
}

/// The result a cut-off call answers.
#[must_use]
pub fn interrupted_result(retry_safe: bool) -> &'static str {
    if retry_safe {
        INTERRUPTED_SAFE_CALL
    } else {
        INTERRUPTED_CALL
    }
}

/// Tells the model which of the calls a host marked [`INTERRUPTED_CALL`]
/// only read, and may simply be run again; every other keeps the warning
/// that it may or may not have taken effect.
pub fn mark_retry_safe(history: &mut [Message], interrupted: &InFlight) {
    for message in history {
        if let MessageContent::ToolResult {
            tool_call_id,
            content,
        } = &message.content
        {
            let safe = interrupted
                .calls
                .iter()
                .any(|c| c.retry_safe && &c.call_id == tool_call_id);
            if safe && content.as_text() == Some(INTERRUPTED_CALL) {
                *message = Message::tool_result(tool_call_id.clone(), INTERRUPTED_SAFE_CALL);
            }
        }
    }
}

/// What the person is told when a session they open again was cut off:
/// which calls may have taken effect, by tool, and that nothing ran again.
#[must_use]
pub fn interrupted_warning(interrupted: &InFlight) -> Option<String> {
    if !interrupted.turn && interrupted.calls.is_empty() {
        return None;
    }
    let unsafe_tools: Vec<&str> = interrupted
        .unsafe_calls()
        .map(|c| c.tool.as_deref().unwrap_or("a tool"))
        .collect();
    Some(if unsafe_tools.is_empty() {
        "interrupted: sven stopped while this conversation was working; its last answer was cut \
         off. Nothing was run again."
            .to_string()
    } else {
        format!(
            "interrupted: sven stopped while this conversation was working: {} tool call(s) \
             ({}) may or may not have taken effect. They were not run again; check before \
             repeating them.",
            unsafe_tools.len(),
            unsafe_tools.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_stopped_session_had_in_flight_is_found_once() {
        let dir = tempfile::tempdir().unwrap();
        let record = InFlightRecord::beside(&dir.path().join("s.json"));
        assert_eq!(record.path(), dir.path().join("s.json.inflight"));
        record.note_turn();
        record.note_call_started("c1", "read_file");
        record.note_call_started("c2", "shell");
        record.note_call_started("c3", "grep");
        record.note_call_finished("c3");
        // The process stops here.
        let found = record.take_interrupted().expect("in flight");
        assert!(found.turn);
        let calls: Vec<(&str, bool, Option<&str>)> = found
            .calls
            .iter()
            .map(|c| (c.call_id.as_str(), c.retry_safe, c.tool.as_deref()))
            .collect();
        assert_eq!(
            calls,
            [
                ("c1", true, Some("read_file")),
                ("c2", false, Some("shell"))
            ]
        );
        assert_eq!(record.take_interrupted(), None, "taken once");
        record.note_turn();
        record.note_settled();
        assert_eq!(
            record.take_interrupted(),
            None,
            "a turn that ended left nothing"
        );
    }

    #[test]
    fn a_record_an_older_sven_wrote_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let record = InFlightRecord::at(dir.path().join("x.inflight.json"));
        std::fs::write(
            record.path(),
            r#"{"turn":true,"calls":[{"call_id":"c1","retry_safe":false}]}"#,
        )
        .unwrap();
        let found = record.take_interrupted().unwrap();
        assert_eq!(found.calls[0].tool, None);
        assert!(interrupted_warning(&found).unwrap().contains("a tool"));
    }

    #[test]
    fn each_cut_off_call_is_answered_once_and_only_one_that_read_may_run_again() {
        let mut history = vec![
            Message::user("look and deploy"),
            Message::tool_call("c1", "read_file", r#"{"path":"a"}"#),
            Message::tool_call("c2", "shell", r#"{"cmd":"make deploy"}"#),
            Message::tool_call("c0", "grep", "{}"),
            Message::tool_result("c0", "found"),
        ];
        let interrupted = InFlight {
            turn: true,
            calls: vec![
                InFlightCall {
                    call_id: "c1".into(),
                    retry_safe: true,
                    tool: Some("read_file".into()),
                },
                InFlightCall {
                    call_id: "c2".into(),
                    retry_safe: false,
                    tool: Some("shell".into()),
                },
                // Noted, never kept in the conversation.
                InFlightCall {
                    call_id: "c9".into(),
                    retry_safe: false,
                    tool: Some("write_file".into()),
                },
            ],
        };
        let closed = close_interrupted_calls(&mut history, &interrupted);
        assert_eq!(closed, ["c1", "c2"]);
        let results: Vec<(&str, Option<&str>)> = history[5..]
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolResult {
                    tool_call_id,
                    content,
                } => Some((tool_call_id.as_str(), content.as_text())),
                _ => None,
            })
            .collect();
        assert_eq!(
            results,
            [
                ("c1", Some(INTERRUPTED_SAFE_CALL)),
                ("c2", Some(INTERRUPTED_CALL))
            ]
        );
        assert!(
            close_interrupted_calls(&mut history, &interrupted).is_empty(),
            "a call already answered is not answered again"
        );
        let warning = interrupted_warning(&interrupted).unwrap();
        assert!(
            warning.contains("2 tool call(s) (shell, write_file)"),
            "{warning}"
        );
        assert!(warning.contains("not run again"), "{warning}");
    }
}
