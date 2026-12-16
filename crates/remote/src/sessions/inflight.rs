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
//! (`<session id>.inflight.json`, owner-only, replaced atomically) in the
//! record every surface keeps (`sven_session_store::inflight`), so a host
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

use sven_model::Message;
use sven_session_store::inflight::InFlightRecord;
use uuid::Uuid;

pub use sven_session_store::inflight::{InFlight, InFlightCall, INTERRUPTED_SAFE_CALL};

use super::SessionStore;

impl SessionStore {
    pub(super) fn inflight_file(&self, session: Uuid) -> std::path::PathBuf {
        self.dir.join(format!("{session}.inflight.json"))
    }

    fn inflight(&self, session: Uuid) -> InFlightRecord {
        InFlightRecord::at(self.inflight_file(session))
    }

    /// A turn of `session` starts.
    pub fn note_turn(&self, session: Uuid) {
        self.inflight(session).note_turn();
    }

    /// A call of `session` to `tool` starts.
    pub fn note_call_started(&self, session: Uuid, call_id: &str, tool: &str) {
        self.inflight(session).note_call_started(call_id, tool);
    }

    /// A call of `session` finished (its result is in the kept conversation).
    pub fn note_call_finished(&self, session: Uuid, call_id: &str) {
        self.inflight(session).note_call_finished(call_id);
    }

    /// Nothing of `session` is in flight any more: its turn ended.
    pub fn note_settled(&self, session: Uuid) {
        self.inflight(session).note_settled();
    }

    /// What `session` had in flight when its host stopped, taken: the next
    /// open finds nothing.
    #[must_use]
    pub fn take_interrupted(&self, session: Uuid) -> Option<InFlight> {
        self.inflight(session).take_interrupted()
    }
}

/// Tells the model which of the calls [`super::reopen`] marked interrupted
/// only read, and may simply be run again; every other keeps the warning
/// that it may or may not have taken effect.
pub fn mark_retry_safe(history: &mut [Message], interrupted: &InFlight) {
    sven_session_store::inflight::mark_retry_safe(history, interrupted);
}

#[cfg(test)]
mod tests {
    use super::super::reopen;
    use super::*;
    use sven_model::MessageContent;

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
                    retry_safe: true,
                    tool: Some("read_file".into()),
                },
                InFlightCall {
                    call_id: "c2".into(),
                    retry_safe: false,
                    tool: Some("shell".into()),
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
                    tool: None,
                },
                InFlightCall {
                    call_id: "c2".into(),
                    retry_safe: false,
                    tool: None,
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
