// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A turn of a `conversation` step (SL-SPEC-014 SCX-7): the turn executor
//! hands it to the conversation it was started in.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent session
//! architecture then you can procure our services by sending an email to
//! info@swedishembedded.com.

use sven_hsm::Event;
use sven_kernel::EventSink;
use sven_vocab::TurnRequest;

use super::TurnExecutor;

impl TurnExecutor {
    /// A turn of a `conversation` step: not this session's to take. The
    /// conversation's own agent takes it, and the machine is told how it
    /// ended (the loop calls first, then the end, in one signal).
    pub(super) async fn conversation_turn(&self, req: &TurnRequest, sink: &EventSink) {
        let outcome = match &self.conversation_turns {
            Some(turns) => turns.take_turn(req).await,
            None => Err("no conversation is attached to this run".to_string()),
        };
        let event = match outcome {
            Ok(end) => Event::Internal(sven_hsm::event::InternalEvent::Custom {
                name: sven_vocab::loop_calls::LOOP_TURN_SIGNAL.to_string(),
                payload: serde_json::to_value(&end).unwrap_or_default(),
            }),
            Err(error) => Event::LlmFailed { error },
        };
        let _ = sink.emit(event).await;
    }
}
