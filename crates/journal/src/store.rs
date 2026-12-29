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
//! <root>/<conversation>/spool/             outputs of commands still running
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
use std::sync::Arc;

use sha2::{Digest, Sha256};
use sven_vocab::OutputCut;

use crate::body::{Body, Content, INLINE_LIMIT};
use crate::entry::{Entry, Writer};
use crate::id::EntryId;
use crate::kept::{Captured, CapturedText};
use crate::raw::{Fact, RawEntry};
use crate::reader::{conversation_dir, parse, JournalReader, Kept, JOURNAL_FILE, PAYLOAD_DIR};
use crate::spool::SpoolFile;

/// A conversation's journal, open for appending.
#[derive(Debug)]
pub struct JournalFile {
    pub(crate) conversation: String,
    pub(crate) dir: PathBuf,
    reader: JournalReader,
    pub(crate) file: File,
    pub(crate) next_seq: u64,
    /// Called after every durable append.
    appended: Option<AppendedHook>,
}

/// What is told that entries were appended; see [`JournalFile::on_appended`].
#[derive(Clone)]
struct AppendedHook(Arc<dyn Fn() + Send + Sync>);

impl std::fmt::Debug for AppendedHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AppendedHook")
    }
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
        crate::live::wait_for_closing(&dir);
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
        let (entries, good) = parse::<RawEntry>(&bytes, &path)?;
        if good < bytes.len() as u64 {
            file.set_len(good)?;
            file.sync_data()?;
        }
        crate::spool::sweep(&dir);
        let next_seq = entries.last().map_or(1, |e| e.seq + 1);
        Ok(Self {
            conversation: conversation.to_string(),
            reader: JournalReader::new(root, conversation),
            dir,
            file,
            next_seq,
            appended: None,
        })
    }

    /// Has `hook` called after every append of entries is durable, whoever
    /// made it: how a front learns of an entry no one told it of. It runs
    /// under the journal's lock, so it must not block (wake a task, send
    /// on an unbounded channel). A later call replaces the hook.
    pub fn on_appended(&mut self, hook: impl Fn() + Send + Sync + 'static) {
        self.appended = Some(AppendedHook(Arc::new(hook)));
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
        self.append_in(thread, writer, at_ms, None, bodies)
    }

    /// [`Self::append`], each entry naming the answer `answer_id`.
    ///
    /// # Errors
    ///
    /// As [`Self::append`].
    pub fn append_in(
        &mut self,
        thread: &str,
        writer: &Writer,
        at_ms: u64,
        answer_id: Option<&str>,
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
            let seq = self.next_seq + offset as u64;
            body.check_refs(&self.conversation, seq)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
            let entry = Entry {
                conversation: self.conversation.clone(),
                thread: thread.to_string(),
                seq,
                writer: writer.clone(),
                at_ms,
                answer_id: answer_id.map(str::to_string),
                body,
            };
            serde_json::to_writer(&mut batch, &entry).map_err(io::Error::other)?;
            batch.push(b'\n');
            entries.push(entry);
        }
        self.write_batch(&batch, entries.len())?;
        Ok(entries)
    }

    /// Writes `count` serialized lines in one write, durably, and takes
    /// their numbers.
    fn write_batch(&mut self, batch: &[u8], count: usize) -> io::Result<()> {
        if count == 0 {
            return Ok(());
        }
        self.file.write_all(batch)?;
        self.file.sync_data()?;
        self.next_seq += count as u64;
        if let Some(AppendedHook(hook)) = &self.appended {
            hook();
        }
        Ok(())
    }

    /// Appends `facts`, numbered on from the last entry, each exactly as it
    /// was written: its writer, thread, time and body (no content is moved
    /// out, so the body stays the one its writer compares it with).
    ///
    /// # Errors
    ///
    /// A fact's body is not an object with a `kind`, or the batch cannot be
    /// written; then nothing is.
    pub fn append_facts(&mut self, facts: Vec<Fact>) -> io::Result<Vec<RawEntry>> {
        let entries: Vec<RawEntry> = facts
            .into_iter()
            .enumerate()
            .map(|(offset, fact)| RawEntry {
                conversation: self.conversation.clone(),
                thread: fact.thread,
                seq: self.next_seq + offset as u64,
                writer: fact.writer,
                at_ms: fact.at_ms,
                answer_id: None,
                body: fact.body,
            })
            .collect();
        self.write_raw(&entries)?;
        Ok(entries)
    }

    /// Appends entries another writer numbered (the server's, read before
    /// this host numbers the conversation), exactly as they are.
    ///
    /// # Errors
    ///
    /// [`io::ErrorKind::InvalidInput`] when they are not of this
    /// conversation or do not continue its numbering without a gap; nothing
    /// is written then.
    pub fn adopt(&mut self, entries: &[RawEntry]) -> io::Result<()> {
        for (offset, entry) in entries.iter().enumerate() {
            if entry.conversation != self.conversation || entry.seq != self.next_seq + offset as u64
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "entry {} of {} does not continue {} at {}",
                        entry.seq,
                        entry.conversation,
                        self.conversation,
                        self.next_seq + offset as u64
                    ),
                ));
            }
        }
        self.write_raw(entries)
    }

    fn write_raw(&mut self, entries: &[RawEntry]) -> io::Result<()> {
        let mut batch = Vec::new();
        for entry in entries {
            if entry
                .body
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .is_none()
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "an entry's body is an object that names its kind",
                ));
            }
            serde_json::to_writer(&mut batch, entry).map_err(io::Error::other)?;
            batch.push(b'\n');
        }
        self.write_batch(&batch, entries.len())
    }

    /// Every entry written so far, each body as written.
    ///
    /// # Errors
    ///
    /// As [`read`](crate::read).
    pub fn raw_entries(&self) -> io::Result<Vec<RawEntry>> {
        crate::reader::read_raw(self.root(), &self.conversation)
    }

    fn root(&self) -> &Path {
        self.dir.parent().unwrap_or(Path::new("."))
    }

    /// Moves `content` out to a payload when it is longer than `limit` bytes.
    fn store_longer_than(&self, content: &mut Content, limit: usize) -> io::Result<()> {
        let Content::Inline { text } = content else {
            return Ok(());
        };
        if text.len() <= limit {
            return Ok(());
        }
        *content = Content::Stored {
            digest: self.keep(text.as_bytes())?,
            bytes: text.len() as u64,
        };
        Ok(())
    }

    /// Keeps `bytes` as a payload, whole whatever their size, and answers
    /// the digest an entry names them by. Durable when it returns.
    ///
    /// # Errors
    ///
    /// The payload cannot be written.
    pub fn keep(&self, bytes: &[u8]) -> io::Result<String> {
        let digest = hex::encode(Sha256::digest(bytes));
        let path = self.dir.join(PAYLOAD_DIR).join(&digest);
        if !path.exists() {
            sven_roots::write_atomic(&path, bytes, sven_roots::Durability::Durable)?;
        }
        Ok(digest)
    }

    /// Keeps the output `kept`: in the entry when it is short, else its spool
    /// becomes a payload. The text (none when none of it could be kept), and
    /// what it lacks of what the command wrote.
    pub(crate) fn keep_output(&self, mut kept: Captured) -> (Option<Content>, Option<OutputCut>) {
        let content = match std::mem::replace(&mut kept.text, CapturedText::Short(String::new())) {
            CapturedText::Short(text) => Ok(Content::text(text)),
            CapturedText::Spooled(spool) => self.place(spool),
        };
        match content {
            Ok(content) => (Some(content), kept.cut(kept.kept)),
            Err(e) => {
                kept.stopped = Some(format!("not kept: the disk refused it: {e}"));
                (None, kept.cut(0))
            }
        }
    }

    /// Makes `spool` a payload.
    fn place(&self, spool: SpoolFile) -> io::Result<Content> {
        let content = Content::Stored {
            digest: spool.digest.clone(),
            bytes: spool.bytes,
        };
        let payloads = self.dir.join(PAYLOAD_DIR);
        let path = payloads.join(&spool.digest);
        if !path.exists() {
            crate::spool::make_dir(&payloads)?;
            spool.place(&path)?;
        }
        Ok(content)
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
