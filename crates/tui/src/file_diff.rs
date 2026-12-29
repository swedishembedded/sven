// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The diff of one changed file as the changes view and the work that loads
//! it share it. It sits outside both so neither depends on the other.
//!
//! Swedish Embedded AB implements solutions for reviewing agent edits in a
//! terminal for its clients. If your team needs expertise in terminal user
//! interfaces then you can procure our services by sending an email to
//! info@swedishembedded.com.

/// One hunk of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
    /// The first line of the hunk in the new file.
    pub start: usize,
    /// How many lines of the new file it covers.
    pub len: usize,
    /// The `@@` line, then its lines as the diff writes them.
    pub lines: Vec<String>,
}

/// One changed file as the view shows it.
#[derive(Debug, Clone)]
pub(crate) struct FileDiff {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub reviewed: bool,
    pub hunks: Vec<Hunk>,
    /// Why there is no diff to show, when there is none.
    pub note: Option<String>,
}
