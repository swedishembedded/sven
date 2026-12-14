// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A session's conversation as the control protocol replays it.

use sven_control::{HistoryEntry, HistoryRole};
use sven_model::{ContentPart, Message, MessageContent, Role};

/// `messages` as the turns an attaching client is shown, oldest first: the
/// system prompt is left out, a tool call is named by its tool, and a
/// multimodal message keeps its words.
#[must_use]
pub fn history_entries(messages: &[Message]) -> Vec<HistoryEntry> {
    messages.iter().filter_map(entry).collect()
}

fn entry(message: &Message) -> Option<HistoryEntry> {
    let role = match message.role {
        Role::System => return None,
        Role::User => HistoryRole::User,
        Role::Assistant => HistoryRole::Assistant,
        Role::Tool => HistoryRole::Tool,
    };
    let text = match &message.content {
        MessageContent::Text(text) => text.clone(),
        MessageContent::ContentParts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        MessageContent::ToolCall { function, .. } => format!("[tool_call {}]", function.name),
        MessageContent::ToolResult { content, .. } => {
            content.as_text().unwrap_or_default().to_string()
        }
    };
    Some(HistoryEntry {
        role,
        text,
        attachments: Vec::new(),
    })
}
