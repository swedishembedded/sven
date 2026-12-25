// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements review of what coding agents change for its
// clients. If your team needs expertise in reviewable agent work then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The files a conversation changed (SL-SPEC-004 TUI-20): every path a
//! file-writing tool call that succeeded named, in the order first changed,
//! and whether the person reviewed it since its last change (TUI-21).
//!
//! The lines added and removed are the workspace's to say, so a surface
//! reads them where the files are; this list is what every surface agrees
//! on.

use serde::{Deserialize, Serialize};

use crate::snapshot::{Part, Snapshot, ToolCall, ToolStatus};

/// The tools that write a file, each naming it by its `path` argument.
pub const WRITE_TOOLS: &[&str] = &["edit_file", "write_file"];

/// One file the conversation changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    /// The calls that changed it, oldest first.
    pub calls: Vec<String>,
    /// The person marked it reviewed and it has not changed since.
    pub reviewed: bool,
}

/// The path a call writes, when it is a write that succeeded.
fn written_path(call: &ToolCall) -> Option<String> {
    if call.status != ToolStatus::Succeeded || !WRITE_TOOLS.contains(&call.tool.as_str()) {
        return None;
    }
    let args: serde_json::Value = serde_json::from_str(&call.arguments).ok()?;
    args.get("path")?
        .as_str()
        .filter(|p| !p.is_empty())
        .map(str::to_string)
}

fn writes(snapshot: &Snapshot) -> impl Iterator<Item = (String, &str)> {
    snapshot
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|p| match p {
            Part::Tool(call) => written_path(call).map(|path| (path, call.call_id.as_str())),
            _ => None,
        })
}

/// How many times the conversation changed `path`.
#[must_use]
pub fn changes_to(snapshot: &Snapshot, path: &str) -> usize {
    writes(snapshot).filter(|(p, _)| p == path).count()
}

/// The files the conversation changed, in the order first changed.
#[must_use]
pub fn changed_files(snapshot: &Snapshot) -> Vec<ChangedFile> {
    let mut files: Vec<ChangedFile> = Vec::new();
    for (path, call) in writes(snapshot) {
        match files.iter_mut().find(|f| f.path == path) {
            Some(f) => f.calls.push(call.to_string()),
            None => files.push(ChangedFile {
                path,
                calls: vec![call.to_string()],
                reviewed: false,
            }),
        }
    }
    for f in &mut files {
        f.reviewed = snapshot.reviewed.get(&f.path) == Some(&f.calls.len());
    }
    files
}
