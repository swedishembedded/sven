// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that survive the
// machine they run on stopping, without doing anything twice, for its
// clients. If your team needs expertise in crash-safe agent execution then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! The in-flight record of a local session (the full-screen UI, a headless
//! run with a trajectory), kept from the session's own event stream, and
//! what opening the session again does with it.
//!
//! The record is `sven_session_store::inflight`'s, the one a `sven rc` host
//! keeps: a turn is noted with its first event, each call as it starts and
//! finishes, and the record goes when the turn ends. On opening, each call
//! the trajectory kept without a result is answered as interrupted and the
//! person is told what may have taken effect; nothing is run again.

use std::path::Path;

use sven_machines::AgentEvent;
use sven_session_store::inflight::{close_interrupted_steps, interrupted_warning, InFlightRecord};

/// Notes what a session has in flight from its events.
#[derive(Debug)]
pub struct InFlightTap {
    record: InFlightRecord,
    turn_open: bool,
}

impl InFlightTap {
    /// The tap of the session kept in `session_file` (its trajectory).
    #[must_use]
    pub fn beside(session_file: &Path) -> Self {
        Self {
            record: InFlightRecord::beside(session_file),
            turn_open: false,
        }
    }

    /// Notes `event`. A surface that keeps the conversation as calls start
    /// and finish calls this after keeping it.
    pub fn observe(&mut self, event: &AgentEvent) {
        if matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. }) {
            if self.turn_open {
                self.record.note_settled();
            }
            self.turn_open = false;
            return;
        }
        if !self.turn_open {
            self.record.note_turn();
            self.turn_open = true;
        }
        match event {
            AgentEvent::ToolCallStarted(call) => {
                self.record.note_call_started(&call.id, &call.name)
            }
            AgentEvent::ToolCallFinished { call_id, .. } => self.record.note_call_finished(call_id),
            _ => {}
        }
    }
}

/// Opens the session kept in `session_file` again: whatever its last run had
/// in flight is taken, each call `steps` kept without a result is answered as
/// interrupted, and the warning for the person is returned.
pub fn reopen_interrupted(session_file: &Path, steps: &mut [atif::TraceStep]) -> Option<String> {
    let interrupted = InFlightRecord::beside(session_file).take_interrupted()?;
    close_interrupted_steps(steps, &interrupted);
    interrupted_warning(&interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::ToolCall;

    #[test]
    fn a_turn_cut_off_mid_call_is_found_and_its_call_answered_on_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.json");
        let mut tap = InFlightTap::beside(&file);
        let call = |id: &str, name: &str| {
            AgentEvent::ToolCallStarted(ToolCall {
                id: id.into(),
                name: name.into(),
                args: serde_json::json!({}),
            })
        };
        // A finished turn leaves nothing.
        tap.observe(&AgentEvent::TextDelta("hi".into()));
        tap.observe(&AgentEvent::TurnComplete);
        assert_eq!(reopen_interrupted(&file, &mut []), None);

        tap.observe(&call("c1", "shell"));
        // The process stops here.
        let mut step = atif::TraceStep::new(1, atif::StepOrigin::Agent, "");
        step.tool_calls = Some(vec![atif::ToolInvocation::new("c1", "shell")]);
        let mut steps = vec![step];
        let warning = reopen_interrupted(&file, &mut steps).expect("interrupted");
        assert!(warning.contains("shell"), "{warning}");
        let results = &steps[0].observation.as_ref().unwrap().results;
        assert_eq!(results[0].source_call_id.as_deref(), Some("c1"));
        assert_eq!(reopen_interrupted(&file, &mut steps), None, "taken once");
    }
}
