// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The parts of a message: where a reply's words and calls go, and how
//! streamed words are placed and recorded words replace them.

use sven_journal::Content;
use sven_vocab::goal::Goal;

use crate::frame::chars;
use crate::snapshot::{GoalView, Message, Part, Role, StepKey, ToolCall, ToolStatus};

pub(super) fn message_key(answer: &str, role: Role) -> String {
    let role = match role {
        Role::User => "user",
        _ => "assistant",
    };
    format!("answer:{answer}:{role}")
}

/// The text of `content`, or a placeholder for content kept elsewhere.
pub(super) fn shown(content: &Content) -> String {
    match content {
        Content::Inline { text } => text.clone(),
        Content::Stored { bytes, .. } => format!("[{bytes} bytes kept by the record]"),
        Content::Artifact { id, version } => match version {
            Some(v) => format!("[artifact {id} version {v}]"),
            None => format!("[artifact {id}]"),
        },
    }
}

/// What a card shows of a result: the tool's own output while the entry
/// holds it, else the part of it that the model was shown.
pub(super) fn of_result<'a>(output: &'a Content, returned: Option<&'a Content>) -> &'a Content {
    match (output, returned) {
        (Content::Stored { .. }, Some(returned)) => returned,
        _ => output,
    }
}

/// Marks `seq` as the first entry of `message`, with its journal id when the
/// conversation is known.
pub(super) fn first_entry(message: &mut Message, seq: u64, conversation: Option<&str>) {
    if message.entry.is_none() {
        message.entry = Some(seq);
        message.entry_id = conversation.map(|c| format!("{c}#{seq}"));
    }
}

/// The milliseconds from `start` to `end`; none unless both are known. A
/// clock that ran backwards gives zero, never a negative time.
pub(super) fn elapsed(start: Option<u64>, end: Option<u64>) -> Option<u64> {
    start.zip(end).map(|(s, e)| e.saturating_sub(s))
}

pub(super) fn goal_view(goal: &Goal, by: Option<String>, met_by_person: bool) -> GoalView {
    let status = serde_json::to_value(goal.status)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    GoalView {
        objective: goal.objective.clone(),
        status,
        by,
        met_by_person,
    }
}

/// The words part of `reply` (reasoning or text) in `message`.
pub(super) fn words_part(message: &mut Message, reply: u32, reasoning: bool) -> &mut Part {
    let at = message.parts.iter().position(|p| match p {
        Part::Text { reply: r, .. } => !reasoning && *r == reply,
        Part::Reasoning { reply: r, .. } => reasoning && *r == reply,
        // Notes and calls are never a reply's words.
        _ => false,
    });
    let at = at.unwrap_or_else(|| {
        // Reasoning goes before the reply's text and calls; text before its calls.
        let before = message
            .parts
            .iter()
            .position(|p| match p {
                Part::Text { reply: r, .. } => reasoning && *r == reply || *r > reply,
                Part::Reasoning { reply: r, .. } => *r > reply,
                Part::Tool(call) => call.reply >= reply,
                // A note stays where it happened; words go after it.
                _ => false,
            })
            .unwrap_or(message.parts.len());
        let part = if reasoning {
            Part::Reasoning {
                reply,
                text: String::new(),
                complete: false,
            }
        } else {
            Part::Text {
                reply,
                text: String::new(),
                complete: false,
            }
        };
        message.parts.insert(before, part);
        before
    });
    &mut message.parts[at]
}

/// Replaces the words of `reply` with the recorded `text`.
pub(super) fn set_words(message: &mut Message, reply: u32, reasoning: bool, text: &str) {
    if text.is_empty() {
        message.parts.retain(|p| match p {
            Part::Text { reply: r, .. } => reasoning || *r != reply,
            Part::Reasoning { reply: r, .. } => !reasoning || *r != reply,
            _ => true,
        });
        return;
    }
    if let Part::Text {
        text: t, complete, ..
    }
    | Part::Reasoning {
        text: t, complete, ..
    } = words_part(message, reply, reasoning)
    {
        *t = text.to_string();
        *complete = true;
    }
}

/// Places streamed `text` at `offset` of the words of `reply`. A duplicate
/// changes nothing; a frame past the end (a lost frame) is refused.
pub(super) fn place_words(
    message: &mut Message,
    reply: u32,
    reasoning: bool,
    offset: u64,
    text: &str,
) -> bool {
    let (Part::Text {
        text: t, complete, ..
    }
    | Part::Reasoning {
        text: t, complete, ..
    }) = words_part(message, reply, reasoning)
    else {
        return true;
    };
    if *complete {
        return true;
    }
    let held = chars(t);
    if offset > held {
        return false;
    }
    let skip = usize::try_from(held - offset).unwrap_or(usize::MAX);
    t.extend(text.chars().skip(skip));
    true
}

pub(super) fn tool_part<'m>(
    message: &'m mut Message,
    call_id: &str,
    tool: &str,
    reply: u32,
    step: Option<StepKey>,
) -> &'m mut ToolCall {
    let at = message
        .parts
        .iter()
        .position(|p| matches!(p, Part::Tool(c) if c.call_id == call_id));
    let at = at.unwrap_or_else(|| {
        message.parts.push(Part::Tool(ToolCall {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            reply,
            arguments: String::new(),
            description: None,
            status: ToolStatus::Running,
            started_ms: None,
            duration_ms: None,
            output: None,
            progress: None,
            media: Vec::new(),
            entities: Vec::new(),
            step,
        }));
        message.parts.len() - 1
    });
    match &mut message.parts[at] {
        Part::Tool(call) => {
            call.reply = reply;
            call
        }
        _ => unreachable!("the position was found as a tool part"),
    }
}
