// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one conversation
// from every surface, for its clients. If your team needs expertise in
// terminal interfaces for agent runtimes then you can procure our services
// by sending an email to info@swedishembedded.com.
//! What a person does on another surface for a session this terminal records
//! (SL-SPEC-004 TUI-28): their message appears in the session's input box as
//! theirs, named "Name wrote: text", and the person at the terminal sends it
//! to the agent; their decision on a waiting call, or answer to the agent's
//! question, closes the terminal's question at once with that answer.
//!
//! The terminal does not send such a message to the agent itself: a turn
//! that another surface starts must run confined as `sven rc` runs (SEC-1),
//! and the terminal's agent has the terminal's permissions. A turn the person
//! starts at the terminal keeps them (D-18), so the person who sends it
//! decides.

use sven_session_store::SessionId;

use crate::app::input_state::append_paragraph;
use crate::app::App;
use crate::ui::toast::Toast;

/// One thing a person did on another surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromElsewhere {
    /// A message to `session`, written by `author` (none: the owner).
    Message {
        session: String,
        text: String,
        author: Option<String>,
    },
    /// A decision on the call `call_id` (the session's approval id) waits for.
    Decision {
        session: String,
        call_id: String,
        approved: bool,
    },
    /// An answer to the question `id` the session's agent asked.
    Answer {
        session: String,
        id: String,
        answer: String,
    },
}

/// The id the terminal's question for approval `call_id` has.
#[must_use]
pub fn approval_question_id(call_id: &str) -> String {
    format!("approval:{call_id}")
}

/// What the input box is given of `text` by `author`: the owner's words as
/// they are; someone else's named.
fn as_written(text: &str, author: Option<&str>) -> String {
    match author {
        Some(author) => format!("{author} wrote: {text}"),
        None => text.to_string(),
    }
}

impl App {
    /// Carries out `done`, a person's action on another surface.
    pub(crate) fn take_from_elsewhere(&mut self, done: FromElsewhere) {
        match done {
            FromElsewhere::Message {
                session,
                text,
                author,
            } => {
                let written = as_written(&text, author.as_deref());
                let id = SessionId::from_string(session);
                let writer = author.as_deref().unwrap_or("You");
                if id == self.sessions.active_id {
                    append_paragraph(&mut self.input.buffer, &mut self.input.cursor, &written);
                    self.ui.completion = None;
                    self.ui.push_toast(Toast::info(format!(
                        "{writer} wrote on another surface: Enter sends it to the agent"
                    )));
                } else if let Some(entry) = self.sessions.get_mut(&id) {
                    // Its input is parked in the entry until the person switches to it.
                    let mut buffer = entry.stored_input_buffer.take().unwrap_or_default();
                    let mut cursor = entry.stored_input_cursor.unwrap_or(buffer.len());
                    append_paragraph(&mut buffer, &mut cursor, &written);
                    entry.stored_input_buffer = Some(buffer);
                    entry.stored_input_cursor = Some(cursor);
                    self.ui.push_toast(Toast::info(format!(
                        "{writer} wrote to another chat on another surface: it waits in that chat's input box"
                    )));
                }
            }
            FromElsewhere::Decision {
                call_id, approved, ..
            } => {
                self.answer_question(
                    &approval_question_id(&call_id),
                    if approved { "yes" } else { "no" },
                );
            }
            FromElsewhere::Answer { id, answer, .. } => self.answer_question(&id, &answer),
        }
    }

    /// Answers the question `id` on screen with `answer` and takes it down:
    /// the first answer from anywhere is the one.
    fn answer_question(&mut self, id: &str, answer: &str) {
        if self
            .ui
            .question_modal
            .as_ref()
            .is_some_and(|m| m.id() == id)
        {
            if let Some(modal) = self.ui.question_modal.take() {
                modal.answer_with(answer.to_string());
            }
        }
    }
}
