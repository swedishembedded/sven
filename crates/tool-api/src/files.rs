// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Files a service keeps for the session's conversation, as tools reach
//! them: fetched by handle into the working directory, and published from it
//! as a file of the conversation the person sees.
//!
//! A tool is handed these only in a session of such a service; elsewhere it
//! has none and works on paths alone.
//!
//! Swedish Embedded AB implements solutions for agents that share files with
//! the people they work for for its clients. If your team needs expertise in
//! agent file handling then you can procure our services by sending an email
//! to info@swedishembedded.com.

use std::path::Path;

use async_trait::async_trait;

pub use sven_vocab::ArtifactRef;

/// The scheme of a handle a service keeps (`mcp-file://files/<id>`).
pub const HANDLE_PREFIX: &str = "mcp-file://";

/// The largest file a conversation keeps: the sven service's own limit on
/// one file (5 GiB, what one upload to its store takes).
pub const MAX_SHARED_FILE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// The media type a file is declared as to a service that keeps it, told by
/// its extension; anything not named is `application/octet-stream`. The one
/// table every upload of sven uses.
#[must_use]
pub fn media_type_of(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "tif" | "tiff" => "image/tiff",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "yaml" | "yml" => "application/yaml",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "xz" => "application/x-xz",
        "bz2" => "application/x-bzip2",
        "zst" => "application/zstd",
        "7z" => "application/x-7z-compressed",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "step" | "stp" => "model/step",
        "stl" => "model/stl",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

/// Fetches a file a service keeps for the conversation, named by its handle,
/// into the working directory.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait HandleFetcher: Send + Sync {
    /// Where the file was saved, as a path relative to the working directory.
    ///
    /// # Errors
    /// The file cannot be fetched or saved; the message says why.
    async fn fetch(&self, handle: &str) -> Result<String, String>;
}

/// Makes a file a file of the conversation: the person sees it there with a
/// download link and every later model reads it by its handle. Which files
/// may go is the publisher's to decide (a host's reach).
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait FilePublisher: Send + Sync {
    /// The handle of `path` as a file of the conversation, of type
    /// `mime_type`.
    ///
    /// # Errors
    /// It may not be shared from here, cannot be read, or the service refused
    /// it; the message says why.
    async fn publish(&self, path: &Path, mime_type: &str) -> Result<ArtifactRef, String>;
}

/// A [`FilePublisher`] a session carries: cloned with the session's context,
/// and shown in its debug output by name only.
#[derive(Clone)]
pub struct ConversationFiles(pub std::sync::Arc<dyn FilePublisher>);

impl std::fmt::Debug for ConversationFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ConversationFiles")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_type_is_told_by_its_extension_whatever_its_case() {
        assert_eq!(
            media_type_of(Path::new("a/report.JSON")),
            "application/json"
        );
        assert_eq!(media_type_of(Path::new("build.zip")), "application/zip");
        assert_eq!(media_type_of(Path::new("data.tar.gz")), "application/gzip");
        assert_eq!(media_type_of(Path::new("table.csv")), "text/csv");
        assert_eq!(media_type_of(Path::new("photo.jpeg")), "image/jpeg");
        assert_eq!(
            media_type_of(Path::new("no-extension")),
            "application/octet-stream"
        );
        assert_eq!(
            media_type_of(Path::new("firmware.bin")),
            "application/octet-stream"
        );
    }
}
