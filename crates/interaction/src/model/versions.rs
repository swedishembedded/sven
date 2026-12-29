// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Versions of a message and withdrawn entries (ADR 0013).
//!
//! The journal never rewrites, so an edit, a rerun or a removal is an entry
//! about earlier entries. The model folds them while it applies entries in
//! the order of their numbers, which makes the result the same for every
//! delivery order of the live frames and for every entry delivered again:
//!
//! * `version_started { from_entry }` takes the messages whose first entry is
//!   `from_entry` or later out of the shown conversation. They are an earlier
//!   version of the place where the conversation diverged.
//! * The next entry that begins a message begins the new version. That
//!   message, the one where the versions diverge, lists them
//!   ([`Message::versions`](crate::snapshot::Message::versions)); the chosen
//!   one is the latest.
//! * `entries_withdrawn` takes the messages whose first entry is in its range
//!   out of the shown conversation.
//!
//! Only the place of a version is kept, never its messages: an earlier
//! version is a record of what was replaced.

use std::collections::{HashMap, HashSet};

use sven_journal::{EntryId, Role, VersionCause};

use super::Model;
use crate::snapshot::{Message, VersionView};

/// One place where the conversation diverged.
#[derive(Debug, Clone)]
struct Place {
    /// The earlier versions, oldest first: the first entry of each, and why
    /// it began (none for the version the conversation started with).
    earlier: Vec<(u64, Option<VersionCause>)>,
    /// The first entry of the chosen version; none until its first message
    /// is recorded.
    chosen: Option<u64>,
    /// Why the chosen version began.
    cause: VersionCause,
}

/// The places of the conversation, and the one still waiting for the message
/// that begins its version.
#[derive(Debug, Default)]
pub(super) struct Versions {
    places: Vec<Place>,
    waiting: Option<Place>,
    /// The entry being applied, while one is: a message that only a note or
    /// the end of a turn shows has no first entry of its own.
    pub(super) applying: Option<u64>,
    /// For such a message, by key, the first entry that showed something of
    /// it. A live frame never sets it, so it does not depend on whether the
    /// frames or the entries came first.
    born: HashMap<String, u64>,
    /// The keys of the messages taken out of the shown conversation: a live
    /// frame that arrives late must not bring one back.
    gone: HashSet<String>,
}

impl Model {
    /// Applies `version_started` from `from` for `cause`.
    pub(super) fn version_started(&mut self, from: &EntryId, cause: VersionCause) {
        if !self.names_this_conversation(from) {
            return;
        }
        let hidden = self.hide(|entry| entry >= from.seq);
        let Some(first) = hidden.iter().copied().min() else {
            // Nothing shown is replaced: the entry is only a note that a
            // version began, and the next message is not a divergence.
            if let Some(waiting) = &mut self.versions.waiting {
                waiting.cause = cause;
            }
            return;
        };
        let continued = self
            .versions
            .places
            .iter()
            .position(|p| p.chosen == Some(first))
            .map(|at| self.versions.places.remove(at));
        // A version nested in what was replaced is part of the record of it.
        self.versions
            .places
            .retain(|p| p.chosen.is_none_or(|c| !hidden.contains(&c)));
        self.versions.waiting = Some(match continued {
            Some(mut place) => {
                place.earlier.push((first, Some(place.cause)));
                place.chosen = None;
                place.cause = cause;
                place
            }
            None => Place {
                earlier: vec![(first, None)],
                chosen: None,
                cause,
            },
        });
        self.show_versions();
    }

    /// Applies `entries_withdrawn` from `from` to `to`.
    pub(super) fn entries_withdrawn(&mut self, from: &EntryId, to: &EntryId) {
        if !self.names_this_conversation(from) || !self.names_this_conversation(to) {
            return;
        }
        let hidden = self.hide(|entry| from.seq <= entry && entry <= to.seq);
        self.versions
            .places
            .retain(|p| p.chosen.is_none_or(|c| !hidden.contains(&c)));
    }

    /// The entry `seq` was applied: when it began the message that begins
    /// the version a `version_started` waits for, the versions are listed
    /// there.
    pub(super) fn version_begins(&mut self, seq: u64) {
        if self.versions.waiting.is_none()
            || !self
                .snapshot
                .messages
                .iter()
                .any(|m| position(m, &self.versions.born) == Some(seq))
        {
            return;
        }
        if let Some(mut place) = self.versions.waiting.take() {
            place.chosen = Some(seq);
            self.versions.places.push(place);
            self.show_versions();
        }
    }

    fn names_this_conversation(&self, id: &EntryId) -> bool {
        self.snapshot
            .conversation
            .as_deref()
            .is_none_or(|c| c == id.conversation)
    }

    /// Takes the messages whose position (see [`position`]) satisfies
    /// `within` out of the shown conversation and returns those positions.
    /// A later frame of an answer taken out changes nothing.
    fn hide(&mut self, within: impl Fn(u64) -> bool) -> Vec<u64> {
        let mut hidden = Vec::new();
        let mut ended = Vec::new();
        let gone = &mut self.versions.gone;
        let born = &self.versions.born;
        self.snapshot.messages.retain(|m| match position(m, born) {
            Some(at) if within(at) => {
                hidden.push(at);
                gone.insert(m.key.clone());
                if let (Role::Assistant, Some(answer)) = (m.role, &m.answer_id) {
                    ended.push(answer.clone());
                }
                false
            }
            _ => true,
        });
        self.ended.extend(ended);
        hidden
    }

    /// Takes out what a late live frame brought back of a message that is
    /// out of the shown conversation: a message no entry has recorded.
    pub(super) fn drop_what_is_gone(&mut self) {
        let gone = &self.versions.gone;
        if !gone.is_empty() {
            self.snapshot
                .messages
                .retain(|m| m.entry.is_some() || !gone.contains(&m.key));
        }
    }

    /// The entry being applied showed something of the message `key`.
    pub(super) fn touched(&mut self, key: &str) {
        if let Some(seq) = self.versions.applying {
            self.versions.born.entry(key.to_string()).or_insert(seq);
        }
    }

    /// Writes each place's versions on the message where they diverge.
    fn show_versions(&mut self) {
        let places = &self.versions.places;
        let born = &self.versions.born;
        for message in &mut self.snapshot.messages {
            message.versions = position(message, born)
                .and_then(|at| places.iter().find(|p| p.chosen == Some(at)))
                .map(|place| {
                    place
                        .earlier
                        .iter()
                        .map(|&(entry, cause)| VersionView {
                            entry,
                            cause,
                            chosen: false,
                        })
                        .chain(place.chosen.map(|entry| VersionView {
                            entry,
                            cause: Some(place.cause),
                            chosen: true,
                        }))
                        .collect()
                })
                .unwrap_or_default();
        }
    }
}

/// Where a message stands in the record: its first entry or, for a message
/// that only a note or the end of a turn shows, the first entry that did;
/// the earlier of the two. None for a message only live frames show.
fn position(message: &Message, born: &HashMap<String, u64>) -> Option<u64> {
    [message.entry, born.get(&message.key).copied()]
        .into_iter()
        .flatten()
        .min()
}
