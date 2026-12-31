// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Entries with their bodies kept exactly as written: what crosses between a
//! host and the server that stores its journals. A typed [`Entry`](crate::Entry)
//! reads a kind this release does not know as [`Body::Unknown`] and would
//! write it back emptied; a [`RawEntry`] keeps it whole, so an entry a later
//! release (or the server) wrote goes back unchanged.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::body::Body;
use crate::entry::{Entry, Writer};

/// One entry, its body as written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawEntry {
    pub conversation: String,
    pub thread: String,
    pub seq: u64,
    pub writer: Writer,
    pub at_ms: u64,
    /// The answer the entry belongs to, when it belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// The body: an object with its `kind`.
    pub body: Value,
}

impl RawEntry {
    /// The body as this release reads it ([`Body::Unknown`] for a kind it
    /// does not know).
    #[must_use]
    pub fn typed_body(&self) -> Body {
        serde_json::from_value(self.body.clone()).unwrap_or(Body::Unknown)
    }

    /// The entry as this release reads it: its body typed by
    /// [`typed_body`](Self::typed_body), so a body that does not read as its
    /// kind (a server's tombstone of deleted content) is an entry of a kind
    /// this release does not know, which every view skips (JNL-8).
    #[must_use]
    pub fn typed(&self) -> Entry {
        Entry {
            conversation: self.conversation.clone(),
            thread: self.thread.clone(),
            seq: self.seq,
            writer: self.writer.clone(),
            at_ms: self.at_ms,
            answer_id: self.answer_id.clone(),
            body: self.typed_body(),
        }
    }

    /// Whether `other` records the same fact: the same thread, writer and
    /// body. Its number, time and answer are not compared, which is how a
    /// server tells an entry it already stored from a different one.
    #[must_use]
    pub fn same_fact(&self, other: &Self) -> bool {
        self.thread == other.thread && self.writer == other.writer && self.body == other.body
    }
}

/// A fact another writer decided, to be appended as it was written: not yet
/// numbered, its body kept whole (a server's `journal_append`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub thread: String,
    pub writer: Writer,
    pub at_ms: u64,
    pub body: Value,
}

/// What [`Journal::rebase`](crate::Journal::rebase) did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rebased {
    /// The journal as it was before, kept beside the new one.
    pub kept_aside: std::path::PathBuf,
    /// Each of the host's own entries the server lacked, as (old, new)
    /// number, in order.
    pub renumbered: Vec<(u64, u64)>,
    /// The entries left out (the one the server will never take).
    pub dropped: Vec<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(body: Value) -> RawEntry {
        serde_json::from_value(serde_json::json!({
            "conversation": "c1", "thread": "main", "seq": 3,
            "writer": { "kind": "host", "id": "h1" }, "at_ms": 7, "body": body,
        }))
        .expect("an entry")
    }

    #[test]
    fn a_body_that_does_not_read_as_its_kind_is_an_unknown_entry() {
        let tombstone = raw(serde_json::json!({ "kind": "message", "withdrawn": true }));
        let entry = tombstone.typed();
        assert_eq!(entry.body, Body::Unknown);
        assert_eq!(
            (entry.seq, entry.at_ms),
            (3, 7),
            "the entry keeps its place"
        );
        let message = raw(
            serde_json::json!({ "kind": "message", "role": "user", "content": { "form": "inline", "text": "hi" } }),
        );
        assert!(matches!(message.typed().body, Body::Message { .. }));
    }
}
