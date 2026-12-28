// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that know the plan they are working
// through without carrying it in every request, for its clients. If your team
// needs expertise in agent context budgets then you can procure our services
// by sending an email to info@swedishembedded.com.

//! The loop block of a person's turn (SL-SPEC-014 AWR-2): a short text a host
//! sets while the conversation has a loop, which the request builder puts on
//! the newest message of each request. It is applied to a copy of the history
//! and never stored, so it does not accumulate and nothing about it is lost
//! by a compaction or a restart.

use std::sync::{Arc, PoisonError, RwLock};

use sven_model::Message;

/// What the host wants said about the conversation's loop, now.
#[derive(Debug, Clone, Default)]
pub struct SharedLoopBlock(Arc<RwLock<Option<String>>>);

impl SharedLoopBlock {
    /// Sets the block, or clears it with `None`.
    pub fn set(&self, block: Option<String>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = block;
    }

    /// The block now.
    #[must_use]
    pub fn get(&self) -> Option<String> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Ends `messages` with the block, when there is one: on the text of the
    /// newest message, or as a message of its own after a tool call.
    pub fn apply(&self, messages: &mut Vec<Message>) {
        let Some(block) = self.get() else {
            return;
        };
        let Some(newest) = messages.last_mut() else {
            return;
        };
        if !crate::time_budget::attach(newest, &block) {
            messages.push(Message::user(block));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_model::{MessageContent, ToolResultContent};

    #[test]
    fn the_block_goes_on_the_newest_message_of_a_copy_and_clearing_it_stops_it() {
        let block = SharedLoopBlock::default();
        let mut messages = vec![Message::user("hello")];
        block.apply(&mut messages);
        assert!(matches!(&messages[0].content, MessageContent::Text(t) if t == "hello"));
        block.set(Some("[Loop x]".into()));
        let mut messages = vec![Message::user("a"), Message::tool_result("c1", "out")];
        block.apply(&mut messages);
        match &messages[1].content {
            MessageContent::ToolResult {
                content: ToolResultContent::Text(t),
                ..
            } => assert_eq!(t, "out\n\n[Loop x]"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(&messages[0].content, MessageContent::Text(t) if t == "a"));
        block.set(None);
        let mut messages = vec![Message::user("a")];
        block.apply(&mut messages);
        assert!(matches!(&messages[0].content, MessageContent::Text(t) if t == "a"));
    }
}
