// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Filesystem tools: direct file read/write/edit/find/attach, and the
//! streaming subprocess-output buffer tools that let the model page through
//! large command output without loading it all into the context window.
//!
//! The `file/` and `buffer/` modules do not reference each other.
//! `GrepMatch`, shared with `sven-tools-ctx`'s `context/store.rs`, lives in
//! `sven-tool-api` (kernel tier) rather than in either domain crate.
mod asr_config;
pub mod buffer;
pub mod file;

pub use asr_config::AsrConfig;

pub use buffer::store::DEFAULT_CAPTURE_QUOTA_BYTES;
pub use buffer::{
    BufGrepTool, BufReadTool, BufStatusTool, BufferSource, BufferStatus, OutputBufferStore,
};
#[cfg(feature = "media")]
pub use file::{
    classify_attachment, load_attachment, AttachError, AttachFileTool, AttachOptions,
    AttachmentKind, HandleFetcher, LoadedAttachment,
};
pub use file::{
    DigestFilesTool, EditFileTool, FindFileTool, HarnessEditTool, HarnessReadTool, ReadFileTool,
    ReadJsonSnapshotTool, ShareFileTool, WriteTool,
};
