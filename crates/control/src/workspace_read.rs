// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Reading the folder a host serves: the request and its answer
//! ([`crate::ControlCommand::ReadWorkspace`]).

use serde::{Deserialize, Serialize};

/// What a server asks to read of the folder a host serves. Paths are
/// relative to that folder and `/`-separated.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceRead {
    /// The entries of a directory (`""` is the folder itself).
    List { path: String },
    /// The text of one file.
    File { path: String },
    /// The working tree's changes against `base` (`None`: `HEAD`). Files git
    /// does not track yet are not part of it.
    Diff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
    },
}

/// What a host answers to a [`WorkspaceRead`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkspaceAnswer {
    /// Directories first, then by name; `truncated` when more existed.
    Listing {
        path: String,
        entries: Vec<WorkspaceEntry>,
        truncated: bool,
    },
    /// `size` is the real size; `text` is `None` for a binary file (not UTF-8,
    /// or holding a NUL) and holds only what was read when `truncated`.
    File {
        path: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        truncated: bool,
    },
    Diff {
        base: String,
        text: String,
        truncated: bool,
        /// Files the working tree has that git does not track and does not
        /// ignore (new files not yet committed), which the diff leaves out;
        /// at most [`MAX_UNTRACKED_LISTED`]. Absent when there are none, and
        /// from an older host.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        untracked: Vec<String>,
    },
    /// The host did not read it, and says why in plain words.
    Refused { message: String },
}

/// The most untracked files a [`WorkspaceAnswer::Diff`] lists.
pub const MAX_UNTRACKED_LISTED: usize = 1000;

/// One entry of a [`WorkspaceAnswer::Listing`]; `size` is 0 for a directory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceEntry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}
