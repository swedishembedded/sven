// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a diagnosis reads (DIA-2): a snapshot of the journal around the
//! flags not yet diagnosed, read only, with secrets stripped before the
//! model sees it.
//!
//! The diagnosis's own thread is never read for flags, so nothing the
//! diagnosis does, its failures included, starts another diagnosis (DIA-7).

use std::collections::BTreeSet;
use std::fmt::Write as _;

use sven_journal::{Body, Content, Entry, JournalReader, Kept};

/// The thread a diagnosis writes its own turns to.
pub const DIAGNOSTICS_THREAD: &str = "diagnostics";

/// Entries of a flag's thread shown before what it names: the steps that led
/// to it.
const CONTEXT_ENTRIES: usize = 12;
/// Characters of one entry the snapshot shows.
const ENTRY_CHARS: usize = 1_500;
/// Bytes read of a content for that: secrets are taken out before the text is
/// cut, so more than is shown.
const CONTENT_BYTES: usize = 64 * 1024;
/// Characters of the whole snapshot; flags and what they name come first,
/// the steps before them while there is room.
const SNAPSHOT_CHARS: usize = 48 * 1024;

/// A snapshot of the journal for one diagnosis.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// The entries shown, one block each, secrets stripped.
    pub text: String,
    /// The ids of the entries shown: the only ones a finding may cite.
    pub seen: BTreeSet<String>,
    /// The highest entry the snapshot covers.
    pub through: u64,
    /// How many flags it diagnoses.
    pub flags: usize,
}

/// The flags written after entry `after` that a diagnosis has not read: on
/// any thread but the diagnosis's own, and not about an entry of it.
#[must_use]
pub fn pending_flags(entries: &[Entry], after: u64) -> Vec<&Entry> {
    let own: BTreeSet<String> = entries
        .iter()
        .filter(|e| e.thread == DIAGNOSTICS_THREAD)
        .map(|e| e.id().to_string())
        .collect();
    entries
        .iter()
        .filter(|e| e.seq > after && e.thread != DIAGNOSTICS_THREAD)
        .filter(|e| match &e.body {
            Body::DiagnosticFlag { refs, .. } => !refs.iter().any(|r| own.contains(&r.to_string())),
            _ => false,
        })
        .collect()
}

/// The snapshot of `reader`'s journal for the flags after `after`, or `None`
/// when there are none.
///
/// # Errors
///
/// The journal cannot be read.
pub fn take(reader: &JournalReader, after: u64) -> std::io::Result<Option<Snapshot>> {
    let entries = reader.entries()?;
    let flags = pending_flags(&entries, after);
    if flags.is_empty() {
        return Ok(None);
    }
    let mut required: BTreeSet<u64> = BTreeSet::new();
    let mut context: BTreeSet<u64> = BTreeSet::new();
    for flag in &flags {
        required.insert(flag.seq);
        let Body::DiagnosticFlag { refs, .. } = &flag.body else {
            continue;
        };
        let named: Vec<u64> = refs
            .iter()
            .filter(|r| r.conversation == reader.conversation())
            .map(|r| r.seq)
            .collect();
        required.extend(&named);
        let from = named.iter().copied().min().unwrap_or(flag.seq);
        context.extend(
            entries
                .iter()
                .filter(|e| e.thread == flag.thread && e.seq < from)
                .rev()
                .take(CONTEXT_ENTRIES)
                .map(|e| e.seq),
        );
    }
    let mut shown: BTreeSet<u64> = BTreeSet::new();
    let mut size = 0;
    let blocks: Vec<(u64, String)> = entries
        .iter()
        .filter(|e| required.contains(&e.seq) || context.contains(&e.seq))
        .map(|e| (e.seq, render(reader, e)))
        .collect();
    // What the flags name first, then the steps before them, newest first.
    for (seq, block) in blocks.iter().filter(|(seq, _)| required.contains(seq)) {
        size += block.len();
        shown.insert(*seq);
    }
    for (seq, block) in blocks
        .iter()
        .rev()
        .filter(|(seq, _)| !required.contains(seq))
    {
        if size + block.len() > SNAPSHOT_CHARS {
            break;
        }
        size += block.len();
        shown.insert(*seq);
    }
    let mut text = String::with_capacity(size);
    let mut seen = BTreeSet::new();
    for (seq, block) in blocks.iter().filter(|(seq, _)| shown.contains(seq)) {
        text.push_str(block);
        seen.insert(format!("{}#{seq}", reader.conversation()));
    }
    Ok(Some(Snapshot {
        text,
        seen,
        through: flags.iter().map(|f| f.seq).max().unwrap_or(after),
        flags: flags.len(),
    }))
}

/// One entry as the diagnosis reads it, secrets stripped.
fn render(reader: &JournalReader, entry: &Entry) -> String {
    let mut out = format!(
        "[{}] thread {} | {}",
        entry.id(),
        entry.thread,
        entry.body.kind()
    );
    match &entry.body {
        Body::Message { role, content, .. } => {
            let _ = write!(out, " ({role:?})\n{}", text(reader, content));
        }
        Body::ToolCall {
            call_id,
            tool,
            arguments,
        } => {
            let _ = write!(out, " {tool} (call {call_id})\n{}", text(reader, arguments));
        }
        Body::ToolResult {
            call_id,
            tool,
            is_error,
            output,
            failure,
            ..
        } => {
            let _ = write!(out, " of {tool} (call {call_id})");
            if *is_error {
                out.push_str(", failed");
            }
            if let Some(failure) = failure {
                let _ = write!(out, ", failure origin {failure:?}");
            }
            let _ = write!(out, "\n{}", text(reader, output));
        }
        other => {
            let _ = write!(
                out,
                "\n{}",
                serde_json::to_string(other).unwrap_or_default()
            );
        }
    }
    let mut block: String = sven_sources::redact(&out)
        .chars()
        .take(ENTRY_CHARS)
        .collect();
    block.push_str("\n\n");
    block
}

fn text(reader: &JournalReader, content: &Content) -> String {
    match reader.start_of(content, CONTENT_BYTES) {
        Ok(Kept::Text(text)) => text,
        Ok(Kept::Removed { bytes, .. }) => format!("(not available: {bytes} bytes removed)"),
        Ok(Kept::Damaged { .. }) => "(not available: damaged)".to_string(),
        Ok(Kept::Artifact { id, .. }) => format!("(artifact {id})"),
        Err(e) => format!("(not available: {e})"),
    }
}
