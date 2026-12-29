// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A tool call in words, for a server that shows the conversation: the
//! words are the interaction model's (`sven_interaction::describe`).

use std::time::Instant;

use sven_control::ControlEvent;
use sven_interaction::describe::describe;
pub(super) use sven_interaction::snapshot::ToolDescription as Described;
use sven_machines::AgentEvent;

impl super::SessionActor {
    /// A tool call in words, after it starts and again, timed, after it
    /// finishes; nothing for any other event.
    pub(super) fn describe_call(&mut self, event: &AgentEvent) -> Option<ControlEvent> {
        let (call_id, described, duration_ms) = match event {
            AgentEvent::ToolCallStarted(call) => {
                let described = describe(&call.name, &call.args);
                self.running
                    .insert(call.id.clone(), (Instant::now(), described.clone()));
                (call.id.clone(), described, None)
            }
            AgentEvent::ToolCallFinished { call_id, .. } => {
                let (started, described) = self.running.remove(call_id)?;
                let ran = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                (call_id.clone(), described, Some(ran))
            }
            _ => return None,
        };
        Some(ControlEvent::ToolCallDescribed {
            session_id: self.id,
            call_id,
            action: described.action,
            title: described.title,
            category: described.category,
            intent: described.intent,
            duration_ms,
        })
    }
}
