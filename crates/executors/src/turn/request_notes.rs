// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the prompt cache of an
// LLM agent intact while its requests carry changing notices for its clients.
// If your team needs expertise in agent prompt caching then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The notices a request carries that its thread never holds: the loop's
//! block, the guidance of tool servers that answered late, and the time the
//! run has left.

use sven_model::Message;

use super::TurnExecutor;

impl TurnExecutor {
    /// Puts the notices of `thread` on `messages`, the copy that goes out.
    ///
    /// Last, so the stored thread never holds a notice; the requests carry
    /// every notice they ever sent, so each begins with the whole previous
    /// one and the provider's cached prefix holds.
    pub(super) fn put_notes(&mut self, thread: &str, messages: &mut Vec<Message>) {
        if let Some(block) = &self.loop_block {
            block.apply(messages);
        }
        if let Some(guidance) = &mut self.late_guidance {
            guidance.apply(thread, messages);
        }
        if let Some(budget) = &self.time_budget {
            self.time_notices
                .entry(thread.to_string())
                .or_default()
                .apply(budget, messages);
        }
    }
}
