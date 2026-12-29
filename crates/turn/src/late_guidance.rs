// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that start at once and still know
// every tool they were given, for its clients. If your team needs expertise
// in agent start-up and context caching then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The guidance of a tool server that answered after the system prompt was
//! built. A session whose tools are disclosed on request starts without
//! waiting for its servers (SL-SPEC-012 RSP-12), so a server can answer
//! after the prompt was written, and the prompt does not change after that:
//! a changed prefix would make every cached request start afresh. The
//! guidance such a server gave goes, once, on the newest message of the next
//! request, and every later request carries it on that message again, as
//! the time notice is kept ([`crate::NoticeReplay`]): each request begins
//! with the whole previous one. A history that compaction rewrote has lost
//! the note, so it is told again. A prompt that leaves the guidance out on
//! purpose gets none of it late either.

use std::collections::{BTreeSet, HashMap};

use sven_model::Message;

use crate::server_instructions::{section, SharedServerInstructions, Telling};
use crate::time_budget::{attach, fingerprint};

/// The servers' guidance each thread's requests were told after the prompt.
#[derive(Debug)]
pub struct LateGuidance {
    servers: SharedServerInstructions,
    /// Per thread, the notes its requests carried.
    sent: HashMap<String, Vec<Note>>,
}

/// A note one request carried: where, on which message as it was stored,
/// what it said, and which servers it told.
#[derive(Debug)]
struct Note {
    at: usize,
    stored: u64,
    text: String,
    servers: Vec<String>,
}

impl LateGuidance {
    /// Tells late guidance from `servers`, the store the prompt read.
    #[must_use]
    pub fn new(servers: SharedServerInstructions) -> Self {
        Self {
            servers,
            sent: HashMap::new(),
        }
    }

    /// Puts back every note `thread`'s earlier requests carried on a message
    /// that is still where it was and unchanged, then ends `messages` with
    /// the guidance of every server the prompt and those notes have not told.
    pub fn apply(&mut self, thread: &str, messages: &mut Vec<Message>) {
        let Telling::Told(told, disclosure) = self.servers.telling() else {
            return;
        };
        let sent = self.sent.entry(thread.to_string()).or_default();
        sent.retain(|note| {
            messages
                .get(note.at)
                .is_some_and(|m| fingerprint(m) == note.stored)
        });
        for note in sent.iter() {
            attach(&mut messages[note.at], &note.text);
        }
        let given: BTreeSet<&str> = sent
            .iter()
            .flat_map(|note| note.servers.iter().map(String::as_str))
            .collect();
        let late: Vec<_> = self
            .servers
            .get()
            .into_iter()
            .filter(|s| !told.contains(&s.server) && !given.contains(s.server.as_str()))
            .collect();
        if late.is_empty() {
            return;
        }
        let Some(newest) = messages.len().checked_sub(1) else {
            return;
        };
        let text = section(&late, disclosure).trim_start().to_string();
        let stored = fingerprint(&messages[newest]);
        if attach(&mut messages[newest], &text) {
            let servers = late.into_iter().map(|s| s.server).collect();
            sent.push(Note {
                at: newest,
                stored,
                text,
                servers,
            });
        } else {
            // After a tool call: a message of its own, which a later request
            // cannot keep where it was; the next request tells it again.
            messages.push(Message::user(text));
        }
    }
}
