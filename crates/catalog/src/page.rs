// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms whose terminal, browser and
// editor offer the same commands, for its clients. If your team needs
// expertise in agent protocols then you can procure our services by sending
// an email to info@swedishembedded.com.
//! Pages of the command menu (SL-SPEC-011 section 14.1): a client follows
//! `next_cursor` until `complete`. A cursor is bound to the generation and
//! the query it was given for; one of another generation or query starts
//! again from the first line, so a client never skips or repeats a line of
//! the menu it shows.

use crate::MenuLine;

/// One page of `lines`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page<'a> {
    pub lines: &'a [MenuLine],
    /// Where the next page starts; `None` on the last page.
    pub next_cursor: Option<String>,
    pub complete: bool,
}

/// The page of `lines` (the menu of generation `generation` for `query`)
/// that starts at `cursor`, at most `size` lines (at least one).
#[must_use]
pub fn page<'a>(
    lines: &'a [MenuLine],
    generation: u64,
    query: &str,
    cursor: Option<&str>,
    size: usize,
) -> Page<'a> {
    let tag = query_tag(query);
    let offset = cursor
        .and_then(|c| {
            let mut parts = c.splitn(3, '.');
            let number = parts.next()?.parse::<u64>().ok()?;
            let given = parts.next()?;
            let offset = parts.next()?.parse::<usize>().ok()?;
            (number == generation && given == tag).then_some(offset)
        })
        .unwrap_or(0)
        .min(lines.len());
    let end = offset.saturating_add(size.max(1)).min(lines.len());
    let complete = end == lines.len();
    Page {
        lines: &lines[offset..end],
        next_cursor: (!complete).then(|| format!("{generation}.{tag}.{end}")),
        complete,
    }
}

/// A short tag of `query` (FNV-1a, 64 bits): enough to tell a cursor of
/// another query, never a secret.
fn query_tag(query: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in query.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}
