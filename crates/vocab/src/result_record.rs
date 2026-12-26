// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that say what
// they hold and what they lost for its clients. If your team needs expertise
// in auditable agent evidence then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a record of a tool result needs to know that the result's text does
//! not say: whether the tool cut its output before sven got it, and which
//! version of a file the output was read from (SL-SPEC-002 CTX-1, CTX-5),
//! and whether its failure is a defect of the system rather than of the task
//! (DIA-1).
//!
//! The tool that produced the result is the only party that knows either, so
//! it attaches a [`ResultRecord`] to its output
//! ([`ToolOutput::with_cut`](crate::ToolOutput::with_cut),
//! [`ToolOutput::with_file_version`](crate::ToolOutput::with_file_version)),
//! and the executor hands it on with the result
//! ([`SessionEvent::ResultShown`](crate::SessionEvent::ResultShown)) to
//! whoever keeps the record.

use std::any::Any;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// The facts about a result a record keeps beside its text.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResultRecord {
    /// The tool kept only part of what it produced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<OutputCut>,
    /// The file the output was read from, as it was then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<FileVersion>,
    /// Where the failure of a failed result comes from, when the tool knows
    /// it is not the task's own (a command exiting non-zero, a compile
    /// error, a refused permission are the task's, and set nothing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureOrigin>,
    /// Typed objects the result names, for clients to show as cards
    /// ([`crate::entity`]); within its bounds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<crate::EntityRef>,
    /// The whole output, when the tool returned part of it and the session
    /// keeps the rest. It is for the recorder in this process, so it is
    /// never on the wire.
    #[serde(skip)]
    pub whole: Option<WholeOutput>,
}

/// The whole output of a tool, held by whoever keeps it (a conversation's
/// journal knows the type inside).
#[derive(Clone)]
pub struct WholeOutput(pub Arc<dyn Any + Send + Sync>);

impl std::fmt::Debug for WholeOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WholeOutput")
    }
}

impl PartialEq for WholeOutput {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for WholeOutput {}

/// Where a failed tool result's failure comes from, when it is not the
/// task's own. A record marks such a result for diagnosis (DIA-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureOrigin {
    /// sven, a connector or a protocol between them failed: the tool could
    /// not do what it was asked for reasons the task does not own (a
    /// connector that does not answer, a publication that was not kept, a
    /// tool that crashed, a recall of something that should be there).
    System,
    /// An origin a later release names.
    #[serde(other)]
    Unknown,
}

impl ResultRecord {
    /// Whether there is nothing to record.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cut.is_none()
            && self.file.is_none()
            && self.failure.is_none()
            && self.entities.is_empty()
            && self.whole.is_none()
    }
}

/// A tool's output that the tool itself cut before it returned it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputCut {
    /// Bytes the tool produced.
    pub total_bytes: u64,
    /// Bytes of it the result holds.
    pub kept_bytes: u64,
    /// Where the rest was, and for how long (for example a session's output
    /// buffer, which ends with the session).
    pub rest: String,
}

/// One version of a file, as a tool read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersion {
    /// The path as the call named it.
    pub path: String,
    /// The SHA-256 of the file's bytes, lowercase hex.
    pub sha256: String,
    /// The file's size in bytes.
    pub bytes: u64,
    /// When the file was last modified, in milliseconds since the Unix epoch,
    /// when the file system said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_ms: Option<u64>,
}
