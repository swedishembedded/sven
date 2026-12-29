// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The chat view, computed from the journal alone (JNL-6): the messages of a
//! thread in order, each tool call with its result, each question with its
//! answer, and where the context was compacted.
//!
//! A forked thread reads its parent up to the entry it was forked after,
//! then its own entries; the parent's later entries are not its.

use std::collections::HashMap;

use crate::body::{Body, Content, ContextCause, Role};
use crate::entry::Entry;
use crate::id::EntryId;

/// One item of the chat view.
#[derive(Debug, Clone, PartialEq)]
pub enum ChatItem {
    Message {
        id: EntryId,
        role: Role,
        content: Content,
        reasoning: Option<Content>,
        /// The images and sounds that came with it, by digest.
        attachments: Vec<Content>,
    },
    /// A tool call and, once it finished, its result.
    Tool {
        id: EntryId,
        call_id: String,
        tool: String,
        arguments: Content,
        result: Option<ToolOutcome>,
    },
    /// A question to the person and, once given, the answer.
    Question {
        id: EntryId,
        questions: Vec<String>,
        answer: Option<Content>,
    },
    /// The history before was compacted into `summary`.
    Compaction {
        id: EntryId,
        summary: Option<Content>,
    },
}

/// How a tool call finished.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub id: EntryId,
    pub output: Content,
    pub is_error: bool,
}

/// The entries `thread` reads, in order: its parent's up to the fork, then
/// its own.
#[must_use]
pub fn thread_entries<'a>(entries: &'a [Entry], thread: &str) -> Vec<&'a Entry> {
    read_thread(entries, thread, 0)
}

fn read_thread<'a>(entries: &'a [Entry], thread: &str, depth: usize) -> Vec<&'a Entry> {
    let fork = entries.iter().find_map(|e| match &e.body {
        Body::ThreadForked {
            thread: forked,
            from_thread,
            after,
        } if forked == thread && depth < 64 => Some((from_thread, after)),
        _ => None,
    });
    let mut read = match fork {
        Some((parent, Some(after))) => read_thread(entries, parent, depth + 1)
            .into_iter()
            .filter(|e| e.seq <= after.seq)
            .collect(),
        _ => Vec::new(),
    };
    read.extend(entries.iter().filter(|e| e.thread == thread));
    read
}

/// The entries `thread` shows: [`thread_entries`] without what a later
/// `version_started` replaced (the entries from its `from_entry` on) and
/// without the range an `entries_withdrawn` names (ADR 0013). It folds the
/// two the way the interaction model does, in the order the thread reads, so
/// an edit, a regeneration or a retry leaves exactly the new version, and
/// the same entries are shown here as in every other view.
///
/// Only the entries of the conversation itself are taken out (messages, tool
/// calls and results, questions, compactions, ends of turns); settings,
/// notes and diagnostics stay, and so do the two entries that do the
/// replacing. A reader that needs every entry (an audit, the raw file) uses
/// [`thread_entries`] or the entries as read.
#[must_use]
pub fn shown_entries<'a>(entries: &'a [Entry], thread: &str) -> Vec<&'a Entry> {
    let mut shown: Vec<&Entry> = Vec::new();
    for entry in thread_entries(entries, thread) {
        match &entry.body {
            Body::VersionStarted { from_entry, .. }
                if from_entry.conversation == entry.conversation =>
            {
                let from = from_entry.seq;
                shown.retain(|e| e.seq < from || !is_conversational(&e.body));
            }
            Body::EntriesWithdrawn {
                from_entry,
                to_entry,
            } if from_entry.conversation == entry.conversation
                && to_entry.conversation == entry.conversation =>
            {
                let (from, to) = (from_entry.seq, to_entry.seq);
                shown.retain(|e| !(from <= e.seq && e.seq <= to && is_conversational(&e.body)));
            }
            _ => {}
        }
        shown.push(entry);
    }
    shown
}

/// Whether the entry belongs to the conversation a version replaces.
fn is_conversational(body: &Body) -> bool {
    matches!(
        body,
        Body::Message { .. }
            | Body::ToolCall { .. }
            | Body::ToolResult { .. }
            | Body::QuestionAsked { .. }
            | Body::QuestionAnswered { .. }
            | Body::ContextTransition { .. }
            | Body::TurnEnded { .. }
    )
}

/// The chat of `thread`, as [`shown_entries`] shows it.
#[must_use]
pub fn chat(entries: &[Entry], thread: &str) -> Vec<ChatItem> {
    let mut items = Vec::new();
    let mut calls: HashMap<&str, usize> = HashMap::new();
    let mut questions: HashMap<&str, usize> = HashMap::new();
    for entry in shown_entries(entries, thread) {
        match &entry.body {
            Body::Message {
                role,
                content,
                reasoning,
                attachments,
                ..
            } => items.push(ChatItem::Message {
                id: entry.id(),
                role: *role,
                content: content.clone(),
                reasoning: reasoning.clone(),
                attachments: attachments.clone(),
            }),
            Body::ToolCall {
                call_id,
                tool,
                arguments,
            } => {
                calls.insert(call_id, items.len());
                items.push(ChatItem::Tool {
                    id: entry.id(),
                    call_id: call_id.clone(),
                    tool: tool.clone(),
                    arguments: arguments.clone(),
                    result: None,
                });
            }
            Body::ToolResult {
                call_id,
                output,
                is_error,
                ..
            } => {
                if let Some(ChatItem::Tool { result, .. }) =
                    calls.get(call_id.as_str()).and_then(|i| items.get_mut(*i))
                {
                    *result = Some(ToolOutcome {
                        id: entry.id(),
                        output: output.clone(),
                        is_error: *is_error,
                    });
                }
            }
            Body::QuestionAsked {
                id, questions: q, ..
            } => {
                questions.insert(id, items.len());
                items.push(ChatItem::Question {
                    id: entry.id(),
                    questions: q.clone(),
                    answer: None,
                });
            }
            Body::QuestionAnswered { id, answer: given } => {
                if let Some(ChatItem::Question { answer, .. }) =
                    questions.get(id.as_str()).and_then(|i| items.get_mut(*i))
                {
                    *answer = Some(given.clone());
                }
            }
            Body::ContextTransition {
                cause: ContextCause::Compaction { .. },
                summary,
                ..
            } => items.push(ChatItem::Compaction {
                id: entry.id(),
                summary: summary.clone(),
            }),
            _ => {}
        }
    }
    items
}
