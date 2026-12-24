// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for crash-safe, append-only agent
// records for its clients. If your team needs expertise in durable local
// storage for agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The local journal: one append-only file per conversation.
//!
//! ```text
//! <root>/<conversation>/journal.jsonl      one Entry per line, seq 1, 2, ...
//! <root>/<conversation>/payloads/<sha256>  content longer than INLINE_LIMIT
//! ```
//!
//! An append writes its whole batch in one write and `fsync`s it before it
//! returns: the journal is read back, like a checkpoint, so it gets the
//! durability `sven_roots::Durability::Durable` gives a replaced file. A
//! payload is written (durably, atomically) before the entry that refers to
//! it. One process writes a conversation at a time: an open journal holds an
//! exclusive lock on its file, so two writers cannot number two entries
//! alike. A crash in the middle of a write leaves a torn last line; the next
//! open cuts it away. A damaged line before the last is an error: nothing is
//! skipped or rewritten silently.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::body::{Body, Content, INLINE_LIMIT};
use crate::entry::{Entry, Writer};
use crate::id::EntryId;
use crate::reader::{conversation_dir, parse, JournalReader, Kept, JOURNAL_FILE, PAYLOAD_DIR};

/// A conversation's journal, open for appending.
#[derive(Debug)]
pub struct JournalFile {
    conversation: String,
    dir: PathBuf,
    reader: JournalReader,
    file: File,
    next_seq: u64,
}

impl JournalFile {
    /// Opens (creating it) `conversation`'s journal under `root`, cuts a torn
    /// last line away and continues its numbering.
    ///
    /// # Errors
    ///
    /// The id cannot name a journal, the file cannot be made, read or
    /// locked (another process writes it), or a line before the last is
    /// damaged.
    pub fn open(root: &Path, conversation: &str) -> io::Result<Self> {
        let dir = conversation_dir(root, conversation)?;
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(JOURNAL_FILE);
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)?;
        file.try_lock().map_err(|e| {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("{} is written by another process: {e}", path.display()),
            )
        })?;
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_end(&mut bytes)?;
        let (entries, good) = parse(&bytes, &path)?;
        if good < bytes.len() as u64 {
            file.set_len(good)?;
            file.sync_data()?;
        }
        let next_seq = entries.last().map_or(1, |e| e.seq + 1);
        Ok(Self {
            conversation: conversation.to_string(),
            reader: JournalReader::new(root, conversation),
            dir,
            file,
            next_seq,
        })
    }

    /// The conversation this journal records.
    #[must_use]
    pub fn conversation(&self) -> &str {
        &self.conversation
    }

    /// The number the next entry takes.
    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.next_seq
    }

    /// Appends `bodies` on `thread` as `writer` at `at_ms`, numbered on from
    /// the last entry, and returns them as written. Content longer than
    /// [`INLINE_LIMIT`] is stored first and referred to by digest.
    ///
    /// # Errors
    ///
    /// A payload or the batch cannot be written or made durable; then no
    /// number is taken, and the next append numbers from the same place.
    pub fn append(
        &mut self,
        thread: &str,
        writer: &Writer,
        at_ms: u64,
        bodies: Vec<Body>,
    ) -> io::Result<Vec<Entry>> {
        let mut entries = Vec::with_capacity(bodies.len());
        let mut batch = Vec::new();
        for (offset, mut body) in bodies.into_iter().enumerate() {
            for content in body.contents_mut() {
                self.store_longer_than(content, INLINE_LIMIT)?;
            }
            for attachment in body.attachments_mut() {
                self.store_longer_than(attachment, 0)?;
            }
            let entry = Entry {
                conversation: self.conversation.clone(),
                thread: thread.to_string(),
                seq: self.next_seq + offset as u64,
                writer: writer.clone(),
                at_ms,
                body,
            };
            serde_json::to_writer(&mut batch, &entry).map_err(io::Error::other)?;
            batch.push(b'\n');
            entries.push(entry);
        }
        if entries.is_empty() {
            return Ok(entries);
        }
        self.file.write_all(&batch)?;
        self.file.sync_data()?;
        self.next_seq += entries.len() as u64;
        Ok(entries)
    }

    /// Moves `content` out to a payload when it is longer than `limit` bytes.
    fn store_longer_than(&self, content: &mut Content, limit: usize) -> io::Result<()> {
        let Content::Inline { text } = content else {
            return Ok(());
        };
        if text.len() <= limit {
            return Ok(());
        }
        let digest = hex::encode(Sha256::digest(text.as_bytes()));
        let path = self.dir.join(PAYLOAD_DIR).join(&digest);
        if !path.exists() {
            sven_roots::write_atomic(&path, text.as_bytes(), sven_roots::Durability::Durable)?;
        }
        *content = Content::Stored {
            digest,
            bytes: text.len() as u64,
        };
        Ok(())
    }

    /// A reader of this journal, which takes no lock.
    #[must_use]
    pub fn reader(&self) -> JournalReader {
        self.reader.clone()
    }

    /// Every entry written so far.
    ///
    /// # Errors
    ///
    /// As [`crate::read`].
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        self.reader.entries()
    }

    /// The entry `id` names, if this journal holds it.
    ///
    /// # Errors
    ///
    /// As [`crate::read`].
    pub fn get(&self, id: &EntryId) -> io::Result<Option<Entry>> {
        if id.seq >= self.next_seq {
            return Ok(None);
        }
        self.reader.get(id)
    }

    /// The text `content` stands for: inline text, or a stored payload
    /// (checked against its digest). `None` for an artifact, which another
    /// store keeps, and for a payload that is missing or does not match;
    /// [`JournalReader::kept`] says which.
    ///
    /// # Errors
    ///
    /// The payload exists but cannot be read.
    pub fn content(&self, content: &Content) -> io::Result<Option<String>> {
        Ok(match self.reader.kept(content)? {
            Kept::Text(text) => Some(text),
            _ => None,
        })
    }
}
