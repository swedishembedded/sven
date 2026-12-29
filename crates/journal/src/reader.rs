// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over agent records then you can procure our services by
// sending an email to info@swedishembedded.com.
//! [`JournalReader`]: reading one conversation's journal and its payloads
//! without writing to it, for recall (CTX-3, CTX-4).
//!
//! A reader takes no lock: entries are only ever appended, a torn last line
//! is not read, and a payload is durable before the entry that names it, so
//! a reader beside the writer sees a prefix of the journal and every payload
//! that prefix names. [`Kept`] says what became of a content: the text as it
//! was kept, or why it is not there.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use serde::de::DeserializeOwned;

use crate::body::Content;
use crate::due::DueResults;
use crate::entry::Entry;
use crate::id::{is_conversation_id, EntryId};
use crate::raw::RawEntry;
use crate::spool::unfinished;

/// How much of a long payload is read at a time.
const PIECE: usize = 256 * 1024;

pub(crate) const JOURNAL_FILE: &str = "journal.jsonl";
pub(crate) const PAYLOAD_DIR: &str = "payloads";
pub(crate) fn conversation_dir(root: &Path, conversation: &str) -> io::Result<PathBuf> {
    if !is_conversation_id(conversation) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{conversation:?} cannot name a journal"),
        ));
    }
    Ok(root.join(conversation))
}

/// Whether `digest` is spelled as a payload's name, so it can be a file name.
fn is_digest(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Every entry of `conversation`'s journal under `root`, in order; none when
/// it has no journal. A torn last line (a write in progress or cut by a
/// crash) is not read.
///
/// # Errors
///
/// The file cannot be read, or a line before the last is not an entry.
pub fn read(root: &Path, conversation: &str) -> io::Result<Vec<Entry>> {
    read_as(root, conversation)
}

/// [`read`], each body kept exactly as written ([`RawEntry`]).
///
/// # Errors
///
/// As [`read`].
pub fn read_raw(root: &Path, conversation: &str) -> io::Result<Vec<RawEntry>> {
    read_as(root, conversation)
}

/// The bytes of the stored content `digest` (the lowercase hex SHA-256 its
/// entry names) of `conversation` under `root`, or `None` when it is not
/// kept here.
///
/// # Errors
///
/// `digest` is not 64 lowercase hex characters, `conversation` cannot name a
/// journal, or the file cannot be read.
pub fn read_payload(root: &Path, conversation: &str, digest: &str) -> io::Result<Option<Vec<u8>>> {
    let hex = digest.len() == 64
        && digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !hex {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a payload digest: {digest:?}"),
        ));
    }
    match std::fs::read(
        conversation_dir(root, conversation)?
            .join(PAYLOAD_DIR)
            .join(digest),
    ) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_as<T: DeserializeOwned>(root: &Path, conversation: &str) -> io::Result<Vec<T>> {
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
pub(crate) fn parse<T: DeserializeOwned>(bytes: &[u8], path: &Path) -> io::Result<(Vec<T>, u64)> {
    let mut entries = Vec::new();
    let mut good = 0usize;
    let mut lines = bytes.split_inclusive(|b| *b == b'\n').peekable();
    while let Some(line) = lines.next() {
        let last = lines.peek().is_none();
        let complete = line.ends_with(b"\n");
        match serde_json::from_slice::<T>(line) {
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

/// What became of a content an entry refers to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept {
    /// The text, as it was kept: inline, or a payload that matches its
    /// digest.
    Text(String),
    /// A payload the entry names is no longer in the store. A payload is
    /// written durably before the entry that names it, so it was removed
    /// afterwards: retention, or someone deleting files.
    Removed { digest: String, bytes: u64 },
    /// A payload is there but does not match its digest, or is not text.
    Damaged { digest: String },
    /// A published artifact version, kept by whoever stores artifacts and
    /// not by the journal.
    Artifact { id: String, version: Option<String> },
}

/// A part of a content: its text and where it lies in the whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// The text of the part, or why there is none.
    pub kept: Kept,
    /// The byte of the whole where the part starts.
    pub start: u64,
    /// The byte of the whole where the part ends (exclusive).
    pub end: u64,
    /// The length of the whole, in bytes.
    pub total: u64,
}

/// A conversation's journal, open for reading only.
#[derive(Debug, Clone)]
pub struct JournalReader {
    root: PathBuf,
    conversation: String,
    due: DueResults,
}

impl JournalReader {
    /// A reader of `conversation`'s journal under `root`. Nothing is opened
    /// until it reads.
    #[must_use]
    pub fn new(root: &Path, conversation: &str) -> Self {
        Self {
            root: root.to_path_buf(),
            conversation: conversation.to_string(),
            due: DueResults::default(),
        }
    }

    /// The results on their way to the journal it reads: those of the
    /// journal's writer, for a reader the writer gave out
    /// ([`Journal::reader`](crate::Journal::reader)); none for another.
    #[must_use]
    pub fn due(&self) -> &DueResults {
        &self.due
    }

    /// The conversation it reads.
    #[must_use]
    pub fn conversation(&self) -> &str {
        &self.conversation
    }

    /// The conversation's directory: its journal, its payloads, and what is
    /// kept beside them (a diagnostic report).
    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.root.join(&self.conversation)
    }

    fn payloads(&self) -> PathBuf {
        self.root.join(&self.conversation).join(PAYLOAD_DIR)
    }

    /// Where the payload `digest` is kept, when it is one's name. The file
    /// may be gone (see [`Kept::Removed`]).
    #[must_use]
    pub fn payload_path(&self, digest: &str) -> Option<PathBuf> {
        is_digest(digest).then(|| self.payloads().join(digest))
    }

    /// Every entry written so far, in order.
    ///
    /// # Errors
    ///
    /// As [`read`].
    pub fn entries(&self) -> io::Result<Vec<Entry>> {
        read(&self.root, &self.conversation)
    }

    /// The entry `id` names, if this journal holds it.
    ///
    /// # Errors
    ///
    /// As [`read`].
    pub fn get(&self, id: &EntryId) -> io::Result<Option<Entry>> {
        if id.conversation != self.conversation {
            return Ok(None);
        }
        let entries = self.entries()?;
        // Numbers have no gap, so entry `seq` is the `seq`th line.
        let at = usize::try_from(id.seq - 1).unwrap_or(usize::MAX);
        Ok(entries
            .get(at)
            .filter(|e| e.seq == id.seq)
            .cloned()
            .or_else(|| entries.into_iter().find(|e| e.seq == id.seq)))
    }

    /// What became of `content`: its text as kept, or why it is not there.
    ///
    /// # Errors
    ///
    /// A payload exists but cannot be read.
    pub fn kept(&self, content: &Content) -> io::Result<Kept> {
        match content {
            Content::Inline { text } => Ok(Kept::Text(text.clone())),
            Content::Stored { digest, bytes } => self.payload(digest, *bytes),
            Content::Artifact { id, version } => Ok(Kept::Artifact {
                id: id.clone(),
                version: version.clone(),
            }),
        }
    }

    /// The payload stored under `digest` (`bytes` long when written).
    fn payload(&self, digest: &str, bytes: u64) -> io::Result<Kept> {
        let Some(path) = self.payload_path(digest) else {
            return Ok(Kept::Damaged {
                digest: digest.to_string(),
            });
        };
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Kept::Removed {
                    digest: digest.to_string(),
                    bytes,
                })
            }
            Err(e) => return Err(e),
        };
        if hex::encode(Sha256::digest(&data)) != digest {
            return Ok(Kept::Damaged {
                digest: digest.to_string(),
            });
        }
        Ok(String::from_utf8(data).map_or_else(
            |_| Kept::Damaged {
                digest: digest.to_string(),
            },
            Kept::Text,
        ))
    }

    /// [`Self::kept`], but of a stored text longer than `most` bytes only its
    /// first `most`: for a view that shows the start of it, whatever its
    /// length. A part is not compared with the digest.
    ///
    /// # Errors
    ///
    /// As [`Self::kept`].
    pub fn start_of(&self, content: &Content, most: usize) -> io::Result<Kept> {
        Ok(self.part_of(content, 0, most)?.kept)
    }

    /// [`Self::kept`], but of a stored text longer than `most` bytes (or read
    /// from `offset`) only the part that starts at byte `offset`, at most
    /// `most` bytes long. A part never splits a character: an `offset`
    /// inside one starts at the next, and the end falls back to the last
    /// whole one. A part is not compared with the digest. Content that is
    /// short and read from the start is given whole, and its [`Part`] spans
    /// all of it.
    ///
    /// # Errors
    ///
    /// As [`Self::kept`].
    pub fn part_of(&self, content: &Content, offset: u64, most: usize) -> io::Result<Part> {
        let whole = |kept: Kept, bytes: u64| Part {
            start: 0,
            end: bytes,
            total: bytes,
            kept,
        };
        let (long, bytes) = match content {
            Content::Stored { digest, bytes } if *bytes > most as u64 || offset > 0 => {
                (digest, *bytes)
            }
            _ => {
                let kept = self.kept(content)?;
                let bytes = if let Kept::Text(text) = &kept {
                    text.len() as u64
                } else {
                    0
                };
                return Ok(whole(kept, bytes));
            }
        };
        let Some(path) = self.payload_path(long) else {
            return Ok(whole(self.kept(content)?, bytes));
        };
        let mut file = match File::open(path) {
            Ok(file) => file,
            // Which it is said as it always is.
            Err(_) => return Ok(whole(self.kept(content)?, bytes)),
        };
        // A character is at most 4 bytes: reading 3 before the end of the part
        // and 3 after its start leaves room to move both ends to a boundary.
        let mut buffer = Vec::with_capacity(most + 3);
        file.seek(SeekFrom::Start(offset.min(bytes)))?;
        file.take(most as u64 + 3).read_to_end(&mut buffer)?;
        // An offset inside a character starts at the next one.
        let skipped = buffer
            .iter()
            .take(3)
            .take_while(|b| (**b & 0b1100_0000) == 0b1000_0000)
            .count();
        let skipped = if offset == 0 { 0 } else { skipped };
        let mut part = buffer.split_off(skipped);
        part.truncate(most);
        let reached_end = offset.min(bytes) + (skipped + part.len()) as u64 >= bytes;
        if !reached_end {
            let held = part.len() - unfinished(&part);
            part.truncate(held);
        }
        let start = (offset.min(bytes) + skipped as u64).min(bytes);
        let end = start + part.len() as u64;
        Ok(Part {
            start,
            end,
            total: bytes,
            kept: String::from_utf8(part).map_or_else(
                |_| Kept::Damaged {
                    digest: long.clone(),
                },
                Kept::Text,
            ),
        })
    }

    /// Why the payload `digest` (`bytes` long when written) cannot be given:
    /// it was removed, does not match its digest or is not text. `None` when
    /// it can. Reads it a piece at a time.
    ///
    /// # Errors
    ///
    /// As [`Self::kept`].
    pub fn missing(&self, digest: &str, bytes: u64) -> io::Result<Option<Kept>> {
        let damaged = Some(Kept::Damaged {
            digest: digest.to_string(),
        });
        let Some(path) = self.payload_path(digest) else {
            return Ok(damaged);
        };
        let mut file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Some(Kept::Removed {
                    digest: digest.to_string(),
                    bytes,
                }))
            }
            Err(e) => return Err(e),
        };
        let mut hash = Sha256::new();
        let mut piece = vec![0; PIECE];
        // The start of a character whose end is in the next piece.
        let mut begun = 0;
        loop {
            let read = file.read(&mut piece[begun..])?;
            if read == 0 {
                break;
            }
            hash.update(&piece[begun..begun + read]);
            let held = begun + read;
            begun = unfinished(&piece[..held]);
            if std::str::from_utf8(&piece[..held - begun]).is_err() {
                return Ok(damaged);
            }
            piece.copy_within(held - begun..held, 0);
        }
        Ok(damaged.filter(|_| begun > 0 || hex::encode(hash.finalize()) != digest))
    }

    /// Every content of the journal whose SHA-256 starts with `prefix` (at
    /// least 16 lowercase hex digits: a whole digest, or the part an
    /// evidence chunk id `c-<16 hex>` is named by), with the entry it is in.
    /// Inline text is hashed to compare; stored content is named by its
    /// digest.
    ///
    /// # Errors
    ///
    /// As [`read`].
    pub fn find_digest(&self, prefix: &str) -> io::Result<Vec<(EntryId, Content)>> {
        if prefix.len() < 16
            || prefix.len() > 64
            || !prefix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for entry in self.entries()? {
            for content in entry.body.contents() {
                let matches = match content {
                    Content::Inline { text } => {
                        hex::encode(Sha256::digest(text.as_bytes())).starts_with(prefix)
                    }
                    Content::Stored { digest, .. } => digest.starts_with(prefix),
                    Content::Artifact { .. } => false,
                };
                if matches
                    && !found
                        .iter()
                        .any(|(id, c)| *id == entry.id() && c == content)
                {
                    found.push((entry.id(), content.clone()));
                }
            }
        }
        Ok(found)
    }
}
