// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A conversation's journal as an ATIF trajectory (SL-SPEC-004 D-34): the
//! journal's chat view fed through the same [`StepAssembler`] sven uses for
//! every trajectory it writes, so a journal and the session it records give
//! the same steps. Long content kept apart from the entries is read through
//! the caller's `read`, which keeps this pure: natively it reads the
//! journal's payload files, in a browser it is handed the bytes.

use atif::{TraceStep, Trajectory};
use sven_journal::{chat, Body, ChatItem, Content, ContextCause, Entry, Role};
use sven_model::Message;

use crate::steps::StepAssembler;

/// The text of `content`: inline, or what `read` finds for a stored payload
/// or an artifact, or a note that says what it was.
fn text_of(content: &Content, read: &dyn Fn(&Content) -> Option<String>) -> String {
    match content {
        Content::Inline { text } => text.clone(),
        Content::Stored { bytes, .. } => {
            read(content).unwrap_or_else(|| format!("[{bytes} bytes kept by the record]"))
        }
        Content::Artifact { id, version } => read(content).unwrap_or_else(|| match version {
            Some(v) => format!("[artifact {id} version {v}]"),
            None => format!("[artifact {id}]"),
        }),
    }
}

/// The steps of `thread` of the conversation `entries` record.
#[must_use]
pub fn steps(
    entries: &[Entry],
    thread: &str,
    read: &dyn Fn(&Content) -> Option<String>,
) -> Vec<TraceStep> {
    let mut assembler = StepAssembler::new();
    for item in chat(entries, thread) {
        match item {
            ChatItem::Message {
                role,
                content,
                reasoning,
                ..
            } => {
                let text = text_of(&content, read);
                match role {
                    Role::Assistant => {
                        if let Some(reasoning) = reasoning {
                            assembler.push_reasoning(&text_of(&reasoning, read));
                        }
                        assembler.push_message(&Message::assistant(text));
                    }
                    Role::Host => assembler.push_system(&text),
                    // A person's words, a runtime note and a peer's message
                    // are what the model was told, as sven's history files
                    // them.
                    _ => assembler.push_message(&Message::user(text)),
                }
            }
            ChatItem::Tool {
                call_id,
                tool,
                arguments,
                result,
                ..
            } => {
                assembler.push_message(&Message::tool_call(
                    &call_id,
                    &tool,
                    text_of(&arguments, read),
                ));
                if let Some(outcome) = result {
                    let output = sven_vocab::tool_result_history_text(
                        text_of(&outcome.output, read),
                        outcome.is_error,
                    );
                    assembler.push_message(&Message::tool_result(&call_id, output));
                }
            }
            ChatItem::Compaction { id, .. } => {
                let cause = entries
                    .iter()
                    .find(|e| e.id() == id)
                    .and_then(|e| match &e.body {
                        Body::ContextTransition {
                            cause:
                                ContextCause::Compaction {
                                    strategy,
                                    tokens_before,
                                    tokens_after,
                                    round,
                                },
                            ..
                        } => Some((*tokens_before, *tokens_after, strategy.to_string(), *round)),
                        _ => None,
                    });
                let (before, after, strategy, round) = cause.unwrap_or((0, 0, String::new(), 0));
                assembler.push_context_compacted(
                    before,
                    after,
                    (!strategy.is_empty()).then_some(strategy.as_str()),
                    (round > 0).then_some(round),
                );
            }
            // A question and its answer are the tool call and result that
            // asked it, which the chat view lists as a tool.
            ChatItem::Question { .. } => {}
        }
    }
    assembler.finish()
}

/// The trajectory of `thread` of the conversation `entries` record, under
/// the conversation's id.
#[must_use]
pub fn trajectory(
    entries: &[Entry],
    thread: &str,
    read: &dyn Fn(&Content) -> Option<String>,
) -> Trajectory {
    let mut trajectory =
        Trajectory::new(crate::ATIF_SCHEMA_VERSION, crate::default_agent_profile());
    trajectory.session_id = entries.first().map(|e| e.conversation.clone());
    trajectory.steps = steps(entries, thread, read);
    trajectory
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_journal::{Writer, MAIN_THREAD};

    fn entry(seq: u64, body: Body) -> Entry {
        Entry {
            conversation: "c1".into(),
            thread: MAIN_THREAD.into(),
            seq,
            writer: Writer::host("h1"),
            at_ms: 1_766_000_000_000 + seq,
            answer_id: Some("a1".into()),
            body,
        }
    }

    fn none(_: &Content) -> Option<String> {
        None
    }

    /// D-34: a journal gives the steps the assembler gives for the same
    /// conversation told as model messages: a person's message, an answer's
    /// reasoning and words, a tool call with its result, a failed one.
    #[test]
    fn a_journal_gives_the_steps_of_the_same_conversation_as_messages() {
        let entries: Vec<Entry> = serde_json::from_value(serde_json::json!([
            {"conversation": "c1", "thread": "main", "seq": 1, "writer": {"kind": "host", "id": "h1"}, "at_ms": 1,
             "answer_id": "a1", "body": {"kind": "message", "role": "user", "content": {"form": "inline", "text": "what is here?"}}},
            {"conversation": "c1", "thread": "main", "seq": 2, "writer": {"kind": "host", "id": "h1"}, "at_ms": 2,
             "answer_id": "a1", "body": {"kind": "message", "role": "assistant", "content": {"form": "inline", "text": "Let me look."},
             "reasoning": {"form": "inline", "text": "List first."}}},
            {"conversation": "c1", "thread": "main", "seq": 3, "writer": {"kind": "host", "id": "h1"}, "at_ms": 3,
             "answer_id": "a1", "body": {"kind": "tool_call", "call_id": "c1", "tool": "list_dir", "arguments": {"form": "inline", "text": "{\"path\":\".\"}"}}},
            {"conversation": "c1", "thread": "main", "seq": 4, "writer": {"kind": "host", "id": "h1"}, "at_ms": 4,
             "answer_id": "a1", "body": {"kind": "tool_result", "call_id": "c1", "tool": "list_dir", "is_error": false, "output": {"form": "inline", "text": "README.md"}}},
            {"conversation": "c1", "thread": "main", "seq": 5, "writer": {"kind": "host", "id": "h1"}, "at_ms": 5,
             "answer_id": "a1", "body": {"kind": "tool_call", "call_id": "c2", "tool": "read_file", "arguments": {"form": "inline", "text": "{\"path\":\"nope\"}"}}},
            {"conversation": "c1", "thread": "main", "seq": 6, "writer": {"kind": "host", "id": "h1"}, "at_ms": 6,
             "answer_id": "a1", "body": {"kind": "tool_result", "call_id": "c2", "tool": "read_file", "is_error": true, "output": {"form": "inline", "text": "no such file"}}},
            {"conversation": "c1", "thread": "main", "seq": 7, "writer": {"kind": "host", "id": "h1"}, "at_ms": 7,
             "answer_id": "a1", "body": {"kind": "message", "role": "assistant", "content": {"form": "inline", "text": "One file."}}},
        ]))
        .unwrap();

        let mut by_hand = StepAssembler::new();
        by_hand.push_message(&Message::user("what is here?"));
        by_hand.push_reasoning("List first.");
        by_hand.push_message(&Message::assistant("Let me look."));
        by_hand.push_message(&Message::tool_call("c1", "list_dir", "{\"path\":\".\"}"));
        by_hand.push_message(&Message::tool_result("c1", "README.md"));
        by_hand.push_message(&Message::tool_call(
            "c2",
            "read_file",
            "{\"path\":\"nope\"}",
        ));
        by_hand.push_message(&Message::tool_result("c2", "error: no such file"));
        by_hand.push_message(&Message::assistant("One file."));

        assert_eq!(steps(&entries, MAIN_THREAD, &none), by_hand.finish());
        let t = trajectory(&entries, MAIN_THREAD, &none);
        assert_eq!(t.session_id.as_deref(), Some("c1"));
        assert!(
            atif::validate::validate_trajectory(&t).is_ok(),
            "a valid ATIF trajectory"
        );
    }

    /// A compaction becomes the assembler's compaction step, with the
    /// counts, strategy and round the journal kept; a stored payload is read
    /// through `read`.
    #[test]
    fn compactions_and_stored_content_come_through() {
        let entries = vec![
            entry(1, Body::message(Role::User, "tidy")),
            entry(
                2,
                Body::ContextTransition {
                    segment: None,
                    cause: ContextCause::Compaction {
                        strategy: sven_vocab::CompactionStrategyUsed::Structured,
                        tokens_before: 9000,
                        tokens_after: 1200,
                        round: 2,
                    },
                    summary: Some(Content::text("Read the Makefile.")),
                    refs: Vec::new(),
                },
            ),
            entry(
                3,
                Body::Message {
                    role: Role::Assistant,
                    content: Content::Stored {
                        digest: "d1".into(),
                        bytes: 4,
                    },
                    reasoning: None,
                    attachments: Vec::new(),
                    origin: None,
                    by: None,
                    files: Vec::new(),
                    mentions: Vec::new(),
                },
            ),
        ];
        let read = |c: &Content| match c {
            Content::Stored { digest, .. } if digest == "d1" => Some("Done".to_string()),
            _ => None,
        };
        let got = steps(&entries, MAIN_THREAD, &read);
        let mut by_hand = StepAssembler::new();
        by_hand.push_message(&Message::user("tidy"));
        by_hand.push_context_compacted(9000, 1200, Some("structured"), Some(2));
        by_hand.push_message(&Message::assistant("Done"));
        assert_eq!(got, by_hand.finish());
    }
}
