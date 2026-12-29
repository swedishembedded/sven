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
        let message = self.message(&key, Role::Assistant, answer, state);
        message.parts.push(part);
        let message_key = message.key.clone();
        self.touched(&message_key);
    }

    /// A live frame reported `text` as an error of `answer`: it shows at
    /// once, marked live until the journal records it.
    pub(super) fn error_in_flight(&mut self, answer: Option<&str>, text: &str) {
        self.note(
            answer,
            Part::Error {
                text: text.to_string(),
                live: true,
            },
        );
    }

    /// The journal recorded `text` as an error of `answer`: it settles the
    /// error a frame showed (the first live one with the same text), else it
    /// is added.
    pub(super) fn error_recorded(&mut self, answer: Option<&str>, text: &str) {
        let key = self.answer_key(answer);
        let live = self.find_message(&key, Role::Assistant).and_then(|m| {
            m.parts.iter_mut().find_map(|p| match p {
                Part::Error { text: t, live } if *live && t.as_str() == text => Some(live),
                _ => None,
            })
        });
        match live {
            Some(live) => *live = false,
            None => self.note(
                answer,
                Part::Error {
                    text: text.to_string(),
                    live: false,
                },
            ),
        }
    }
}
