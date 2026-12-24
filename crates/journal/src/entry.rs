// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! One journal entry: where it belongs, its number, who wrote it, when, and
//! its typed [`Body`](crate::Body).

use serde::{Deserialize, Serialize};

use crate::body::Body;
use crate::id::EntryId;

/// The thread every conversation starts with.
pub const MAIN_THREAD: &str = "main";

/// One entry of a conversation's journal. Never changed once written
/// (JNL-2): a correction is a new entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// The conversation the entry belongs to.
    pub conversation: String,
    /// The thread of that conversation ([`MAIN_THREAD`] unless forked).
    pub thread: String,
    /// The entry's number within the conversation, from 1, with no gap.
    pub seq: u64,
    /// Who wrote it.
    pub writer: Writer,
    /// When it was written, in milliseconds since the Unix epoch (UTC).
    pub at_ms: u64,
    /// The answer it belongs to: the id a server gave the input whose turn
    /// wrote it. Absent for an entry of no answer, and in every entry of a
    /// release before it; a reader that predates it ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// What happened.
    pub body: Body,
}

impl Entry {
    /// The entry's stable id: its conversation and number.
    #[must_use]
    pub fn id(&self) -> EntryId {
        EntryId {
            conversation: self.conversation.clone(),
            seq: self.seq,
        }
    }
}

/// Who wrote an entry. The host that executes writes execution facts; a
/// server writes the facts it decides (an accepted command, an approval).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Writer {
    pub kind: WriterKind,
    /// Which one: a host's run id (fresh each time the host process starts),
    /// a server's own name for itself.
    pub id: String,
}

impl Writer {
    /// The host run `id`.
    #[must_use]
    pub fn host(id: impl Into<String>) -> Self {
        Self {
            kind: WriterKind::Host,
            id: id.into(),
        }
    }

    /// The server named `id`.
    #[must_use]
    pub fn server(id: impl Into<String>) -> Self {
        Self {
            kind: WriterKind::Server,
            id: id.into(),
        }
    }
}

/// The role of an entry's writer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriterKind {
    /// The process that runs the conversation's turns and runs.
    Host,
    /// The server that keeps the conversation and decides who may do what.
    Server,
    /// A role a later release names.
    #[serde(other)]
    Unknown,
}
