// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that survive the
// machine they run on restarting, without doing anything twice, for its
// clients. If your team needs expertise in crash-safe agent execution then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a session had in flight, kept durably beside its conversation
//! (`<session id>.inflight.json`, owner-only, replaced atomically), so a host
//! that restarts knows what it cut off.
//!
//! The record names the turn being answered (its model requests) and every
//! tool call that started and has not finished, each by its id and whether
//! running it again is safe ([`sven_hsm::capability::is_retry_safe_tool`]:
//! it only reads). A call is noted as it starts, after the conversation is
//! kept with the call in it; it leaves the record when it finishes, and the
//! record goes when the turn ends. On opening, what is left was interrupted:
//! a model request is resumable (asking the model again changes nothing
//! outside the run, and the host continues the turn when the server asks
//! for it again); a call is resumable only when it is retry-safe. Nothing is
//! ever run again by the host itself: the model is told, call by call,
//! whether it may simply repeat one or must check first.

use serde::{Deserialize, Serialize};
use sven_model::{Message, MessageContent};
use uuid::Uuid;

use super::SessionStore;

/// The most calls one record keeps: more than a turn starts at once.
const MOST_CALLS: usize = 256;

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
}

impl SessionStore {
    pub(super) fn inflight_file(&self, session: Uuid) -> std::path::PathBuf {
        self.dir.join(format!("{session}.inflight.json"))
    }

    fn read_inflight(&self, session: Uuid) -> Option<InFlight> {
        let text = std::fs::read_to_string(self.inflight_file(session)).ok()?;
        serde_json::from_str(&text)
            .map_err(|e| {
                tracing::warn!(
                    "session {session}: an unreadable in-flight record ({e:?}) is ignored"
                )
            })
            .ok()
    }

    fn write_inflight(&self, session: Uuid, inflight: &InFlight) {
        let written = serde_json::to_string(inflight)
            .map_err(anyhow::Error::from)
            .and_then(|text| sven_config::write_private(&self.inflight_file(session), &text));
        if let Err(e) = written {
            tracing::warn!("session {session}: could not keep what it has in flight: {e:#}");
        }
    }

    /// A turn of `session` starts.
    pub fn note_turn(&self, session: Uuid) {
        self.write_inflight(
            session,
            &InFlight {
                turn: true,
                calls: Vec::new(),
            },
        );
    }

    /// A call of `session` to `tool` starts.
    pub fn note_call_started(&self, session: Uuid, call_id: &str, tool: &str) {
        let mut inflight = self.read_inflight(session).unwrap_or_default();
        if inflight.calls.len() >= MOST_CALLS || inflight.calls.iter().any(|c| c.call_id == call_id)
        {
            return;
        }
        inflight.calls.push(InFlightCall {
            call_id: call_id.to_string(),
            retry_safe: sven_hsm::capability::is_retry_safe_tool(tool),
        });
        self.write_inflight(session, &inflight);
    }

    /// A call of `session` finished (its result is in the kept conversation).
    pub fn note_call_finished(&self, session: Uuid, call_id: &str) {
        let Some(mut inflight) = self.read_inflight(session) else {
            return;
        };
        let before = inflight.calls.len();
        inflight.calls.retain(|c| c.call_id != call_id);
        if inflight.calls.len() != before {
            self.write_inflight(session, &inflight);
        }
    }

    /// Nothing of `session` is in flight any more: its turn ended.
    pub fn note_settled(&self, session: Uuid) {
        let _ = super::remove(&self.inflight_file(session));
    }

    /// What `session` had in flight when its host stopped, taken: the next
    /// open finds nothing.
    #[must_use]
    pub fn take_interrupted(&self, session: Uuid) -> Option<InFlight> {
        let inflight = self.read_inflight(session);
        self.note_settled(session);
        inflight.filter(|i| i.turn || !i.calls.is_empty())
    }
}

/// Tells the model which of the calls [`super::reopen`] marked interrupted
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
            if safe && content.as_text() == Some(super::INTERRUPTED_CALL) {
                *message = Message::tool_result(tool_call_id.clone(), INTERRUPTED_SAFE_CALL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::reopen;
    use super::*;

    #[test]
    fn what_a_stopped_host_had_in_flight_is_found_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::new(dir.path());
        let session = Uuid::new_v4();
        store.note_turn(session);
        store.note_call_started(session, "c1", "read_file");
        store.note_call_started(session, "c2", "shell");
        store.note_call_started(session, "c3", "grep");
        store.note_call_finished(session, "c3");
        // The host stops here.
        let found = store.take_interrupted(session).expect("in flight");
        assert!(found.turn);
        assert_eq!(
            found.calls,
            [
                InFlightCall {
                    call_id: "c1".into(),
                    retry_safe: true
                },
                InFlightCall {
                    call_id: "c2".into(),
                    retry_safe: false
                },
            ]
        );
        assert_eq!(store.take_interrupted(session), None, "taken once");
        store.note_turn(session);
        store.note_settled(session);
        assert_eq!(
            store.take_interrupted(session),
            None,
            "a turn that ended left nothing"
        );
    }

    #[test]
    fn only_a_call_that_only_read_may_be_run_again() {
        let kept = vec![
            Message::user("look and deploy"),
            Message::tool_call("c1", "read_file", r#"{"path":"a"}"#),
            Message::tool_call("c2", "shell", r#"{"cmd":"make deploy"}"#),
        ];
        let mut reopened = reopen(kept);
        let interrupted = InFlight {
            turn: true,
            calls: vec![
                InFlightCall {
                    call_id: "c1".into(),
                    retry_safe: true,
                },
                InFlightCall {
                    call_id: "c2".into(),
                    retry_safe: false,
                },
            ],
        };
        mark_retry_safe(&mut reopened.history, &interrupted);
        let results: Vec<&str> = reopened.history[3..]
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolResult { content, .. } => content.as_text(),
                _ => None,
            })
            .collect();
        assert_eq!(
            results,
            [INTERRUPTED_SAFE_CALL, super::super::INTERRUPTED_CALL]
        );
    }
}
