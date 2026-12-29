// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A conversation the server keeps, read in a terminal: its journal as far
//! as it was read (`journal_follow`), and what changed in it since the last
//! look.
//!
//! `sven rc show <conversation>` reads the journal from the server and prints
//! each message once it is finished; `--follow` keeps reading, so what is
//! written anywhere else - a browser, another terminal - appears here. It
//! only reads: what a person adds goes through the server.

use std::collections::HashMap;
use std::time::Duration;

use uuid::Uuid;

use crate::client::RemoteClient;
use crate::journal_follow::{Follower, ShownMessage};

/// How often `--follow` asks the server for what changed. A read with
/// nothing new is a few bytes each way.
pub const FOLLOW_INTERVAL: Duration = Duration::from_secs(1);

/// One thing to show about the conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A message is finished (or failed): who wrote it and what it says.
    Message {
        role: String,
        failed: bool,
        text: String,
    },
    /// The agent is writing an answer.
    Answering,
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message { role, failed, text } => {
                // Both come from the server and a model: shown, never obeyed
                // by the terminal (`printable`).
                let failed = if *failed { " (failed)" } else { "" };
                write!(
                    f,
                    "{}{failed}: {}",
                    crate::printable::printable(role),
                    crate::printable::printable(text)
                )
            }
            Self::Answering => write!(f, "(the agent is answering...)"),
        }
    }
}

/// What has been shown of each message: its state when last shown.
#[derive(Debug, Default)]
pub struct Transcript {
    shown: HashMap<String, String>,
}

impl Transcript {
    /// The lines `messages` add to what was shown: each message once it is
    /// finished, and a note when one starts being written. A message is
    /// shown again only if it changes state again.
    pub fn changes(&mut self, messages: &[ShownMessage]) -> Vec<Line> {
        let mut lines = Vec::new();
        for message in messages {
            if self.shown.get(&message.id) == Some(&message.state) {
                continue;
            }
            self.shown.insert(message.id.clone(), message.state.clone());
            lines.push(if message.state == "streaming" {
                Line::Answering
            } else {
                Line::Message {
                    role: message.role.clone(),
                    failed: message.state == "failed",
                    text: text_of(&message.parts),
                }
            });
        }
        lines
    }
}

/// A message's parts as one line of text: the text parts as written, and
/// any other part by its type (and name, when it has one), e.g.
/// `[tool_call read_file]`. Parts that are not JSON are shown as they are.
#[must_use]
pub fn text_of(parts: &str) -> String {
    let Ok(serde_json::Value::Array(parts)) = serde_json::from_str::<serde_json::Value>(parts)
    else {
        return parts.to_string();
    };
    parts
        .iter()
        .filter_map(|part| {
            let kind = part.get("type")?.as_str()?;
            if kind == "text" {
                return part.get("text")?.as_str().map(str::to_string);
            }
            let name = part
                .get("name")
                .or_else(|| part.get("message"))
                .and_then(serde_json::Value::as_str);
            Some(match name {
                Some(name) => format!("[{kind} {name}]"),
                None => format!("[{kind}]"),
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One conversation being read: its journal as far as it was read, and
/// what of it has been shown.
pub struct Reader {
    follower: Follower,
    transcript: Transcript,
}

impl Reader {
    #[must_use]
    pub fn new(conversation: Uuid) -> Self {
        Self {
            follower: Follower::new(conversation),
            transcript: Transcript::default(),
        }
    }

    /// Reads the journal from the server and returns what is new to show.
    ///
    /// # Errors
    ///
    /// The server refuses or cannot be asked, or its journal has a hole.
    pub async fn read(&mut self, client: &RemoteClient) -> anyhow::Result<Vec<Line>> {
        self.follower.catch_up(client).await?;
        Ok(self.transcript.changes(&self.follower.shown()))
    }
}

#[cfg(test)]
mod tests {
    use sven_journal::{Body, Role};

    use super::*;
    use crate::client::ConversationNotFound;
    use crate::journal_follow::over_http::{serve, Journal};

    fn message(id: &str, role: &str, state: &str, parts: serde_json::Value) -> ShownMessage {
        ShownMessage {
            id: id.into(),
            role: role.into(),
            state: state.into(),
            parts: parts.to_string(),
        }
    }

    #[test]
    fn a_message_is_shown_once_when_it_is_finished() {
        let mut transcript = Transcript::default();
        let ask = message(
            "m1",
            "user",
            "complete",
            serde_json::json!([{"type": "text", "text": "list files"}]),
        );
        let writing = message("m2", "assistant", "streaming", serde_json::json!([]));
        assert_eq!(
            transcript.changes(&[ask.clone(), writing]),
            vec![
                Line::Message {
                    role: "user".into(),
                    failed: false,
                    text: "list files".into()
                },
                Line::Answering
            ]
        );
        let done = message(
            "m2",
            "assistant",
            "complete",
            serde_json::json!([{"type": "tool_call", "name": "list_dir", "arguments": {}}, {"type": "text", "text": "README.md"}]),
        );
        assert_eq!(
            transcript.changes(&[ask.clone(), done.clone()]),
            vec![Line::Message {
                role: "assistant".into(),
                failed: false,
                text: "[tool_call list_dir] README.md".into()
            }]
        );
        assert!(
            transcript.changes(&[ask, done]).is_empty(),
            "nothing changed, nothing shown"
        );
    }

    #[test]
    fn a_failed_answer_says_so_and_unreadable_parts_are_shown_as_they_are() {
        let mut transcript = Transcript::default();
        let failed = message(
            "m1",
            "assistant",
            "failed",
            serde_json::json!([{"type": "error", "message": "the machine went offline"}]),
        );
        assert_eq!(
            transcript.changes(&[failed])[0].to_string(),
            "assistant (failed): [error the machine went offline]"
        );
        assert_eq!(text_of("not json"), "not json");
    }

    #[tokio::test]
    async fn a_reader_follows_the_servers_journal_and_shows_each_change_once() {
        let id = Uuid::new_v4();
        let journal = Journal::default();
        journal.add(id, Some("a1"), Body::message(Role::User, "list files"));
        let (control, _) = serve(id, journal.clone()).await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let mut reader = Reader::new(id);
        assert_eq!(
            reader.read(&client).await.unwrap(),
            vec![Line::Message {
                role: "user".into(),
                failed: false,
                text: "list files".into()
            }]
        );
        assert!(
            reader.read(&client).await.unwrap().is_empty(),
            "nothing new"
        );
        journal.add(id, Some("a1"), Body::message(Role::Assistant, "README.md"));
        journal.add(
            id,
            Some("a1"),
            Body::TurnEnded {
                stopped: false,
                partial: None,
                context: None,
            },
        );
        assert_eq!(
            reader.read(&client).await.unwrap(),
            vec![Line::Message {
                role: "assistant".into(),
                failed: false,
                text: "README.md".into()
            }]
        );
    }

    #[tokio::test]
    async fn a_conversation_that_is_not_the_persons_is_not_found() {
        let (control, _) = serve(Uuid::new_v4(), Journal::default()).await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let error = Reader::new(Uuid::new_v4()).read(&client).await.unwrap_err();
        assert!(
            error.downcast_ref::<ConversationNotFound>().is_some(),
            "{error}"
        );
    }

    /// `sven rc attach` prints what the server sends: an escape sequence in
    /// a message is shown, never obeyed by the terminal.
    #[test]
    fn a_message_line_cannot_drive_the_terminal() {
        let line = Line::Message {
            role: "assistant".into(),
            failed: false,
            text: "done\u{1b}]52;c;ZXZpbA==\u{7}\nnext".into(),
        };
        let shown = line.to_string();
        assert!(
            !shown.contains('\u{1b}') && !shown.contains('\u{7}'),
            "{shown:?}"
        );
    }
}
