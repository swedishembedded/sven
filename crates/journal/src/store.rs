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
use crate::id::{is_conversation_id, EntryId};

const JOURNAL_FILE: &str = "journal.jsonl";
const PAYLOAD_DIR: &str = "payloads";
fn conversation_dir(root: &Path, conversation: &str) -> io::Result<PathBuf> {
    if !is_conversation_id(conversation) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{conversation:?} cannot name a journal"),
        ));
    }
    Ok(root.join(conversation))
}

/// Every entry of `conversation`'s journal under `root`, in order; none when
/// it has no journal. A torn last line (a write in progress or cut by a
/// crash) is not read.
///
/// # Errors
///
/// The file cannot be read, or a line before the last is not an entry.
pub fn read(root: &Path, conversation: &str) -> io::Result<Vec<Entry>> {
    let path = conversation_dir(root, conversation)?.join(JOURNAL_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(parse(&bytes, &path)?.0)
}

/// The entries of `bytes` and the length of the part that holds them: a
/// last line without its newline, or one that does not parse, is torn.
fn parse(bytes: &[u8], path: &Path) -> io::Result<(Vec<Entry>, u64)> {
    let mut entries = Vec::new();
    let mut good = 0usize;
    let mut lines = bytes.split_inclusive(|b| *b == b'\n').peekable();
    while let Some(line) = lines.next() {
        let last = lines.peek().is_none();
        let complete = line.ends_with(b"\n");
        match serde_json::from_slice::<Entry>(line) {
            Ok(entry) if complete => {
                entries.push(entry);
                good += line.len();
            }
            _ if last => break,
            Err(e) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "{}: entry {} is damaged: {e}",
                        path.display(),
                        entries.len() + 1
                    ),
                ))
            }
            Ok(_) => unreachable!("only the last line can lack its newline"),
        }
    }
    Ok((entries, good as u64))
}

/// A conversation's journal, open for appending.
#[derive(Debug)]
pub struct JournalFile {
    conversation: String,
    dir: PathBuf,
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

    /// Every entry written so far.
    ///
    /// # Errors
    ///
    /// As [`read`].
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        read(
            self.dir.parent().unwrap_or(Path::new(".")),
            &self.conversation,
        )
    }

    /// The entry `id` names, if this journal holds it.
    ///
    /// # Errors
    ///
    /// As [`read`].
    pub fn get(&self, id: &EntryId) -> io::Result<Option<Entry>> {
        if id.conversation != self.conversation || id.seq >= self.next_seq {
            return Ok(None);
        }
        // Numbers have no gap, so entry `seq` is the `seq`th line.
        let entries = self.entries()?;
        Ok(entries
            .get(id.seq as usize - 1)
            .filter(|e| e.seq == id.seq)
            .cloned()
            .or_else(|| entries.into_iter().find(|e| e.seq == id.seq)))
    }

    /// The text `content` stands for: inline text, or a stored payload
    /// (checked against its digest). `None` for an artifact, which another
    /// store keeps, and for a payload that is missing or does not match.
    ///
    /// # Errors
    ///
    /// The payload exists but cannot be read.
    pub fn content(&self, content: &Content) -> io::Result<Option<String>> {
        match content {
            Content::Inline { text } => Ok(Some(text.clone())),
            Content::Stored { digest, .. } => {
                if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Ok(None);
                }
                let bytes = match std::fs::read(self.dir.join(PAYLOAD_DIR).join(digest)) {
                    Ok(bytes) => bytes,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(e),
                };
                if hex::encode(Sha256::digest(&bytes)) != *digest {
                    return Ok(None);
                }
                Ok(String::from_utf8(bytes).ok())
            }
            Content::Artifact { .. } => Ok(None),
        }
    }
}
