// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for exporting agent records of any
// size as training and evaluation data, for its clients. If your team needs
// expertise in agent trajectories then you can procure our services by sending
// an email to info@swedishembedded.com.
//! Writing a trajectory whose tool outputs are longer than memory should
//! hold.
//!
//! A command's whole output can be hundreds of megabytes. [`LongOutputs`]
//! gives [`thread_trajectory`](crate::journal_trajectory::thread_trajectory)
//! a mark in place of such an output, and [`LongOutputs::write`] copies the
//! payload from its file where the mark stands. The document is the same,
//! byte for byte, as if the output had been in it all along.

use std::fs::File;
use std::io::{self, BufWriter, Read, Write};
use std::path::PathBuf;

use serde::Serialize;
use serde_json::ser::Formatter;
use sven_journal::{Content, JournalReader, Kept};

use crate::journal_trajectory::GapPart;

/// An output up to this many bytes is held like every other text.
const HELD_BYTES: u64 = 1024 * 1024;
/// How much of a longer one is copied at a time.
const PIECE: usize = 64 * 1024;

/// The long outputs of one conversation's journal.
pub struct LongOutputs<'a> {
    reader: &'a JournalReader,
    /// What a mark starts with: nothing that was said can hold it.
    mark: String,
}

impl<'a> LongOutputs<'a> {
    #[must_use]
    pub fn new(reader: &'a JournalReader) -> Self {
        Self {
            reader,
            mark: format!("sven-output-{}-", uuid::Uuid::new_v4().simple()),
        }
    }

    /// `content`, the `part` of an entry, as [`JournalReader::kept`] gives it,
    /// a long output as its mark.
    ///
    /// # Errors
    ///
    /// As [`JournalReader::kept`].
    pub fn kept(&self, part: GapPart, content: &Content) -> io::Result<Kept> {
        match content {
            Content::Stored { digest, bytes } if part == GapPart::Output && *bytes > HELD_BYTES => {
                Ok(self
                    .reader
                    .missing(digest, *bytes)?
                    .unwrap_or_else(|| Kept::Text(format!("{}{digest}", self.mark))))
            }
            _ => self.reader.kept(content),
        }
    }

    /// Writes `document` to `out` as JSON, each mark as the output it stands
    /// for.
    ///
    /// # Errors
    ///
    /// `document` is not JSON, `out` cannot be written, or an output is gone
    /// since it was marked.
    pub fn write(&self, document: &impl Serialize, out: impl Write) -> io::Result<()> {
        let mut out = BufWriter::new(out);
        let mut json = serde_json::Serializer::with_formatter(&mut out, Marks { of: self });
        document.serialize(&mut json)?;
        out.flush()
    }

    /// The payload `text` is the mark of.
    fn marked(&self, text: &str) -> Option<PathBuf> {
        self.reader.payload_path(text.strip_prefix(&self.mark)?)
    }
}

/// Compact JSON, with the marks of `of` replaced.
struct Marks<'a> {
    of: &'a LongOutputs<'a>,
}

impl Formatter for Marks<'_> {
    /// A mark needs no escape, so it arrives in one piece.
    fn write_string_fragment<W: Write + ?Sized>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        match self.of.marked(fragment) {
            Some(path) => copy_escaped(File::open(path)?, writer),
            None => writer.write_all(fragment.as_bytes()),
        }
    }
}

/// Copies `text`, which is UTF-8, as the inside of a JSON string, escaped as
/// `serde_json` escapes it. Only ASCII is, so where a piece ends does not
/// matter.
fn copy_escaped<W: Write + ?Sized>(mut text: impl Read, out: &mut W) -> io::Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        let read = text.read(&mut piece)?;
        if read == 0 {
            return Ok(());
        }
        let mut rest = &piece[..read];
        while let Some(at) = rest
            .iter()
            .position(|b| *b < 0x20 || matches!(b, b'"' | b'\\'))
        {
            out.write_all(&rest[..at])?;
            match rest[at] {
                b'"' => out.write_all(b"\\\"")?,
                b'\\' => out.write_all(b"\\\\")?,
                b'\n' => out.write_all(b"\\n")?,
                b'\r' => out.write_all(b"\\r")?,
                b'\t' => out.write_all(b"\\t")?,
                0x08 => out.write_all(b"\\b")?,
                0x0c => out.write_all(b"\\f")?,
                control => write!(out, "\\u{control:04x}")?,
            }
            rest = &rest[at + 1..];
        }
        out.write_all(rest)?;
    }
}
