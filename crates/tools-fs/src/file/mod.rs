// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>

// SPDX-License-Identifier: Apache-2.0
//! File operation tools.
//!
//! Images and audio (`attach_file`, `load_attachment`, images in `read_file`)
//! are compiled in with the `media` feature, on by default; transcribing audio
//! for a model that cannot hear (`asr`) needs the `asr` feature on Linux.

#[cfg(all(target_os = "linux", feature = "asr"))]
pub mod asr;
#[cfg(feature = "media")]
pub mod attach_file;
#[cfg(feature = "media")]
pub mod attachment;
pub mod digest;
pub mod edit_file;
pub mod find_file;
pub mod harness_doc;
pub mod read_file;
pub mod share_file;
pub mod snapshot;
pub mod write_file;

#[cfg(feature = "media")]
pub use attach_file::{AttachFileTool, HandleFetcher};
#[cfg(feature = "media")]
pub use attachment::{
    classify as classify_attachment, load_attachment, AttachError, AttachOptions, AttachmentKind,
    LoadedAttachment,
};
pub use digest::DigestFilesTool;
pub use edit_file::EditFileTool;
pub use find_file::FindFileTool;
pub use harness_doc::{HarnessEditTool, HarnessReadTool};
pub use read_file::ReadFileTool;
pub use share_file::ShareFileTool;
pub use snapshot::ReadJsonSnapshotTool;
pub use write_file::WriteTool;
