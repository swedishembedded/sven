// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The message of a snapshot: a person's words or a whole answer, what came
//! with it, and what its requests used. Re-exported by [`super`], where every
//! other part of the snapshot is.

use serde::{Deserialize, Serialize};
use sven_journal::{Content, Role, VersionCause};
use sven_vocab::loop_plan::MessageOrigin;

use super::{MessageState, Part};

/// One message of the conversation: a person's words, or a whole answer
/// with every reply and tool call in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Stable within the snapshot: `answer:<id>:<role>` for a message of an
    /// answer, `entry:<seq>` for one the record names only by its entry.
    pub key: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// The first journal entry of the message, once one is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<u64>,
    /// That entry's id in the journal (`<conversation>#<seq>`, the form
    /// `sven_journal::EntryId` spells): what a surface names to edit,
    /// regenerate or fork from the message. Absent until an entry is
    /// recorded, and for a model fed from frames alone, which does not know
    /// the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    pub state: MessageState,
    pub parts: Vec<Part>,
    /// How many images or sounds came with it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: usize,
    /// What came with it, one per attachment, as the record keeps it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<Attachment>,
    /// What the answer's model requests used and cost, summed; known from
    /// the live frames the model has seen (the journal holds no usage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Where it came from when it is not a person's words: a loop's prompt,
    /// which a surface draws as a step line (JRN-4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    /// Where the conversation diverged at this message (ADR 0013): every
    /// version that started here, in the order they began, with the first
    /// entry of each, why it began and which one is shown (the latest).
    /// Empty for a message that no edit, rerun or retry replaced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<VersionView>,
    /// Who wrote a person's words when it is not the conversation's owner:
    /// an opaque reference the server resolves for display (ADR 0014).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The names of the files the person attached, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// What the message names or points at, each as a surface shows it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// The conversation's mode when an answer began (`plan` is shown as a
    /// plan to approve), from the settings the record held then. Only for
    /// a message the record names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// One version of the conversation from a message on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionView {
    /// The first journal entry of the version's first message.
    pub entry: u64,
    /// Why the version began; absent for the version the conversation
    /// started with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<VersionCause>,
    /// Whether this is the version the snapshot shows.
    pub chosen: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Message {
    /// A message with nothing in it yet, keyed `key`.
    pub(crate) fn blank(
        key: String,
        role: Role,
        answer_id: Option<String>,
        state: MessageState,
    ) -> Self {
        Self {
            key,
            role,
            answer_id,
            entry: None,
            entry_id: None,
            state,
            parts: Vec::new(),
            attachments: 0,
            media: Vec::new(),
            usage: None,
            origin: None,
            versions: Vec::new(),
            author: None,
            files: Vec::new(),
            mentions: Vec::new(),
            mode: None,
        }
    }

    /// The message's text: its text parts, joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// An image or a sound that came with a message or a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// The data URL it is, inline, or where the record keeps it (always by
    /// digest for what the journal recorded).
    pub content: Content,
    /// Its media type (`image/png`) when the content names it: an inline
    /// data URL does; one kept by digest does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

impl Attachment {
    /// An attachment of `content`, its media type read from the data URL
    /// when the content is one.
    #[must_use]
    pub fn of(content: &Content) -> Self {
        let media_type = match content {
            Content::Inline { text } => text
                .strip_prefix("data:")
                .and_then(|rest| rest.split([';', ',']).next())
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            _ => None,
        };
        Self {
            content: content.clone(),
            media_type,
        }
    }
}

/// What model requests used and cost: tokens, and dollars when the provider
/// reports them. Counters the provider did not report are zero.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}
