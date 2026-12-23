// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! Addresses: the stable id of an entry, and what may name a conversation.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// The longest conversation id a journal is kept under.
const MAX_CONVERSATION_ID: usize = 128;

/// Whether `id` can name a conversation's journal: 1 to 128 ASCII letters,
/// digits, `-`, `_` and `.`, and not only dots. Nothing else reaches a path.
#[must_use]
pub fn is_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_CONVERSATION_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !id.bytes().all(|b| b == b'.')
}

/// The stable address of one entry: `<conversation>#<seq>`. Recall and
/// summaries refer to entries by it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntryId {
    pub conversation: String,
    pub seq: u64,
}

impl fmt::Display for EntryId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.conversation, self.seq)
    }
}

/// A string that is not an [`EntryId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryIdError(pub String);

impl fmt::Display for EntryIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "not an entry id: {:?} (expected <conversation>#<number>)",
            self.0
        )
    }
}

impl std::error::Error for EntryIdError {}

impl FromStr for EntryId {
    type Err = EntryIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (conversation, seq) = text
            .rsplit_once('#')
            .ok_or_else(|| EntryIdError(text.to_string()))?;
        let seq = seq
            .parse::<u64>()
            .ok()
            .filter(|seq| *seq > 0)
            .ok_or_else(|| EntryIdError(text.to_string()))?;
        if !is_conversation_id(conversation) {
            return Err(EntryIdError(text.to_string()));
        }
        Ok(Self {
            conversation: conversation.to_string(),
            seq,
        })
    }
}

impl Serialize for EntryId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for EntryId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}
