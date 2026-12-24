// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Bringing a local journal back onto the server's numbering when the two
//! diverged: the server numbered the conversation while this host could not
//! reach it, or refused an entry it will never take.
//!
//! The server's journal is the conversation's canonical record, so its
//! entries keep their numbers. The host's own entries the server lacks are
//! renumbered after the server's head, in their order, and every reference
//! to one of them (`<conversation>#<seq>` anywhere in a body) follows it.
//! An entry the server already stores (the same thread, writer and body) is
//! not written twice. The journal as it was is kept beside the new one
//! (`journal.<n>.diverged.jsonl`), so nothing written is lost.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{self, Write};

use serde_json::Value;

use crate::raw::{RawEntry, Rebased};
use crate::reader::JOURNAL_FILE;
use crate::store::JournalFile;

impl JournalFile {
    /// Rebases this journal on the server's: entries up to `confirmed` are
    /// the same in both, `server` holds the server's entries after it (from
    /// `confirmed + 1`, without a gap), and the entry numbered `drop`, if
    /// any, is left out. Unchanged when nothing differs.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] when `server` does not continue from
    /// `confirmed` or names another conversation; the file cannot be read or
    /// replaced. On an error the journal is as it was.
    pub fn rebase(
        &mut self,
        confirmed: u64,
        server: &[RawEntry],
        drop: Option<u64>,
    ) -> io::Result<Rebased> {
        for (offset, entry) in server.iter().enumerate() {
            if entry.conversation != self.conversation || entry.seq != confirmed + 1 + offset as u64
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "the server's entry {} does not follow {confirmed}",
                        entry.seq
                    ),
                ));
            }
        }
        let local = self.raw_entries()?;
        let (prefix, tail): (Vec<RawEntry>, Vec<RawEntry>) =
            local.iter().cloned().partition(|e| e.seq <= confirmed);
        let mut next = confirmed + server.len() as u64 + 1;
        let mut moved: BTreeMap<u64, u64> = BTreeMap::new();
        let mut matched: BTreeSet<usize> = BTreeSet::new();
        let mut rebased = Rebased::default();
        let mut own = Vec::new();
        for entry in tail {
            if Some(entry.seq) == drop {
                rebased.dropped.push(entry.seq);
                continue;
            }
            let stored = server
                .iter()
                .enumerate()
                .find(|(at, s)| !matched.contains(at) && s.same_fact(&entry));
            if let Some((at, s)) = stored {
                matched.insert(at);
                moved.insert(entry.seq, s.seq);
                continue;
            }
            moved.insert(entry.seq, next);
            rebased.renumbered.push((entry.seq, next));
            own.push(RawEntry { seq: next, ..entry });
            next += 1;
        }
        for entry in &mut own {
            follow_references(&mut entry.body, &self.conversation, &moved);
        }
        let rebuilt: Vec<RawEntry> = prefix
            .into_iter()
            .chain(server.iter().cloned())
            .chain(own)
            .collect();
        if rebuilt == local {
            return Ok(rebased);
        }
        rebased.kept_aside = self.replace(&rebuilt)?;
        Ok(rebased)
    }

    /// Replaces the file with `entries`: written and locked beside it, the
    /// old one moved aside, the new one moved in. The lock follows the new
    /// file, so no other writer can open it in between.
    fn replace(&mut self, entries: &[RawEntry]) -> io::Result<std::path::PathBuf> {
        let mut bytes = Vec::new();
        for entry in entries {
            serde_json::to_writer(&mut bytes, entry).map_err(io::Error::other)?;
            bytes.push(b'\n');
        }
        let fresh_path = self.dir.join(format!("{JOURNAL_FILE}.rebasing"));
        // Left by a rebase a crash cut off: never the journal itself.
        match std::fs::remove_file(&fresh_path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        // Opened for appending, so it is the handle every later append uses.
        let mut fresh = OpenOptions::new()
            .create_new(true)
            .append(true)
            .read(true)
            .open(&fresh_path)?;
        fresh
            .try_lock()
            .map_err(|e| io::Error::other(e.to_string()))?;
        fresh.write_all(&bytes)?;
        fresh.sync_all()?;
        let aside = (1..)
            .map(|n| self.dir.join(format!("journal.{n}.diverged.jsonl")))
            .find(|path| !path.exists())
            .expect("an unused name");
        let current = self.dir.join(JOURNAL_FILE);
        std::fs::rename(&current, &aside)?;
        if let Err(e) = std::fs::rename(&fresh_path, &current) {
            // Put the journal back where it was rather than leave none.
            let _ = std::fs::rename(&aside, &current);
            return Err(e);
        }
        if let Ok(dir) = std::fs::File::open(&self.dir) {
            let _ = dir.sync_all();
        }
        self.file = fresh;
        self.next_seq = entries.last().map_or(1, |e| e.seq + 1);
        Ok(aside)
    }
}

/// Rewrites every `<conversation>#<old>` string in `value` whose `old` moved.
fn follow_references(value: &mut Value, conversation: &str, moved: &BTreeMap<u64, u64>) {
    match value {
        Value::String(text) => {
            if let Some(seq) = text
                .strip_prefix(conversation)
                .and_then(|rest| rest.strip_prefix('#'))
                .and_then(|seq| seq.parse::<u64>().ok())
            {
                if let Some(new) = moved.get(&seq) {
                    *text = format!("{conversation}#{new}");
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| follow_references(item, conversation, moved)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| follow_references(item, conversation, moved)),
        _ => {}
    }
}
