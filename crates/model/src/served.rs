// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose recorded sessions say
// exactly which prompt every model request was served, for its clients. If
// your team needs expertise in agent trajectories as reproducible training
// data then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A request's messages and tools as the digests of
//! [`sven_vocab::served_prompt`].

use sven_vocab::served_prompt::{
    message_sha256, prompt_sha256, system_sha256, tools_sha256, ReplyHead, ServedMessage,
};

use crate::manifest::{sha256_hex, tool_digest};
use crate::{
    ContentPart, Message, MessageContent, Role, ToolContentPart, ToolResultContent, ToolSchema,
};

/// What a request is made of, digested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedParts {
    /// The texts of its system messages, in order.
    pub system: Vec<String>,
    /// The digest of each offered tool definition, in request order.
    pub tools: Vec<String>,
    /// The digest of each history message (system messages excluded).
    pub history: Vec<String>,
    /// The digest of the whole prompt.
    pub sha256: String,
}

impl ServedParts {
    /// The parts of a request made of `messages` and `tools`.
    #[must_use]
    pub fn of(messages: &[Message], tools: &[ToolSchema]) -> Self {
        let system: Vec<String> = messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.as_text().map(str::to_string).unwrap_or_default())
            .collect();
        let tools: Vec<String> = tools.iter().map(tool_digest).collect();
        let history: Vec<String> = messages
            .iter()
            .filter_map(served_message)
            .map(|m| message_sha256(&m))
            .collect();
        let sha256 = prompt_sha256(&system_sha256(&system), &tools_sha256(&tools), &history);
        Self {
            system,
            tools,
            history,
            sha256,
        }
    }
}

/// `message` as a history message of a request; `None` for a system message,
/// which is part of the system digest instead.
#[must_use]
pub fn served_message(message: &Message) -> Option<ServedMessage> {
    let reply = || ReplyHead {
        reasoning: message.reasoning.clone(),
        sampled: message.sampled.as_ref().map(|raw| raw.get().to_string()),
    };
    let words = |text: String| match message.role {
        Role::Assistant => ServedMessage::Assistant {
            text,
            reply: reply(),
        },
        _ => ServedMessage::User { text },
    };
    match (&message.role, &message.content) {
        (Role::System, _) => None,
        (_, MessageContent::Text(text)) => Some(words(text.clone())),
        (_, MessageContent::ContentParts(parts)) => Some(words(
            parts
                .iter()
                .map(|part| match part {
                    ContentPart::Text { text } => text.clone(),
                    ContentPart::Image { image_url, .. } => media("image", image_url),
                    ContentPart::Audio { audio_url, .. } => media("audio", audio_url),
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )),
        (
            _,
            MessageContent::ToolCall {
                tool_call_id,
                function,
            },
        ) => Some(ServedMessage::Call {
            id: tool_call_id.clone(),
            name: function.name.clone(),
            arguments: if function.arguments.trim().is_empty() {
                String::new()
            } else {
                function.arguments.clone()
            },
            reply: reply(),
        }),
        (
            _,
            MessageContent::ToolResult {
                tool_call_id,
                content,
            },
        ) => Some(ServedMessage::Result {
            call_id: tool_call_id.clone(),
            text: result_text(content),
        }),
    }
}

/// A tool result's text: its text parts joined by newlines, as a trajectory
/// keeps it, with each image or sound named by the digest of its data.
fn result_text(content: &ToolResultContent) -> String {
    match content {
        ToolResultContent::Text(text) => text.clone(),
        ToolResultContent::Parts(parts) => parts
            .iter()
            .map(|part| match part {
                ToolContentPart::Text { text } => text.clone(),
                ToolContentPart::Image { image_url } => media("image", image_url),
                ToolContentPart::Audio { audio_url } => media("audio", audio_url),
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// An image or a sound in a digested message: its kind and the digest of its
/// data URL, so two prompts that differ only in a picture differ.
fn media(kind: &str, url: &str) -> String {
    format!("[{kind} sha256:{}]", sha256_hex(url.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FunctionCall;

    #[test]
    fn a_prompt_digest_covers_system_tools_history_and_reasoning() {
        let tool = ToolSchema {
            name: "read".into(),
            description: "Reads.".into(),
            parameters: serde_json::json!({"type": "object"}),
            is_mcp: false,
            strict: false,
        };
        let mut reply = Message::assistant("ok");
        let base = vec![
            Message::system("be brief"),
            Message::user("go"),
            reply.clone(),
        ];
        let parts = ServedParts::of(&base, std::slice::from_ref(&tool));
        assert_eq!(parts.system, vec!["be brief".to_string()]);
        assert_eq!(parts.history.len(), 2);
        reply.reasoning = Some("thinking it over".into());
        let reasoned = vec![base[0].clone(), base[1].clone(), reply];
        assert_ne!(
            ServedParts::of(&reasoned, std::slice::from_ref(&tool)).sha256,
            parts.sha256,
            "a provider that takes reasoning sends it back"
        );
        assert_ne!(ServedParts::of(&base, &[]).sha256, parts.sha256);
        let call = Message {
            role: Role::Assistant,
            content: MessageContent::ToolCall {
                tool_call_id: "c".into(),
                function: FunctionCall {
                    name: "read".into(),
                    arguments: "{\"n\":1}".into(),
                },
            },
            reasoning: None,
            sampled: None,
        };
        assert_eq!(
            served_message(&call),
            Some(ServedMessage::Call {
                id: "c".into(),
                name: "read".into(),
                arguments: "{\"n\":1}".into(),
                reply: ReplyHead::default(),
            })
        );
    }
}
