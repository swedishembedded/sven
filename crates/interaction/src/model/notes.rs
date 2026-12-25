// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What the transcript shows besides words and tool calls (SL-SPEC-004
//! IM-10): errors, compactions, the task list as it changed, and delegated
//! work. Each is a part of the answer it happened in, at the place it
//! happened, so every surface draws it where the terminal does.

use super::Model;
use crate::snapshot::{MessageState, Part, Role};

impl Model {
    /// `part` happened in `answer`: it goes after what that answer showed so
    /// far.
    pub(super) fn note(&mut self, answer: Option<&str>, part: Part) {
        let key = self.answer_key(answer);
        let state = if self.ended.contains(&key) {
            MessageState::Complete
        } else {
            MessageState::Streaming
        };
        self.message(&key, Role::Assistant, answer, state)
            .parts
            .push(part);
    }
}
