// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A file on its way to a conversation's files: opened once, checked to be a
//! regular file on that open descriptor, hashed and sent from it, so what is
//! declared, hashed and sent is one file whatever is renamed or swapped at
//! its path meanwhile. The bytes stream to the store; a file of gigabytes is
//! never held in memory.
//!
//! Swedish Embedded AB implements solutions for moving large files between
//! agents and the services they work for for its clients. If your team needs
//! expertise in reliable file transfer then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::Duration;

use sha2::Digest as _;

/// How long the bytes of a file may take to reach the store: a floor for a
/// slow start, and at least 1 MiB/s after it (5 GiB: about 90 minutes).
#[must_use]
pub(crate) fn upload_timeout(size: u64) -> Duration {
    Duration::from_secs(300 + size / (1024 * 1024))
}

/// How long the server may take to confirm a file arrived: it reads the
/// stored bytes back to check their hash, at least 20 MiB/s.
#[must_use]
pub(crate) fn complete_timeout(size: u64) -> Duration {
    Duration::from_secs(30 + size / (20 * 1024 * 1024))
}

/// A regular file opened for upload, with what is declared of it.
#[derive(Debug)]
pub struct UploadSource {
    file: std::fs::File,
    name: String,
    mime_type: String,
    size: u64,
}

impl UploadSource {
    /// Opens `path` without following a symbolic link at its end and without
    /// waiting on a pipe, and keeps it only when it is a regular file. It is
    /// declared under its file name and `mime_type`.
    ///
    /// # Errors
    ///
    /// It cannot be opened, or is not a regular file (a folder, a device, a
    /// pipe, a socket).
    pub fn open(path: &Path, mime_type: &str) -> anyhow::Result<Self> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        let file = options
            .open(path)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        let meta = file
            .metadata()
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        anyhow::ensure!(meta.is_file(), "{} is not a regular file", path.display());
        let name = path
            .file_name()
            .map_or_else(|| "file".into(), |n| n.to_string_lossy().into_owned());
        Ok(Self {
            file,
            name,
            mime_type: mime_type.to_owned(),
            size: meta.len(),
        })
    }

    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    #[must_use]
    pub fn mime_type(&self) -> &str {
        &self.mime_type
    }

    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The SHA-256 of the file's first `size` bytes, read from the open file
    /// off the async threads, and the file back at its start.
    ///
    /// # Errors
    ///
    /// It cannot be read, or holds fewer bytes than when it was opened.
    pub(crate) async fn hashed(mut self) -> anyhow::Result<(Self, String)> {
        tokio::task::spawn_blocking(move || {
            let mut hasher = sha2::Sha256::new();
            let mut buffer = vec![0u8; 256 * 1024];
            let mut reader = (&self.file).take(self.size);
            let mut read = 0u64;
            loop {
                let n = reader.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buffer[..n]);
                read += n as u64;
            }
            anyhow::ensure!(
                read == self.size,
                "{} changed while it was read; share it again once it is written",
                self.name
            );
            self.file.seek(SeekFrom::Start(0))?;
            Ok((self, format!("{:x}", hasher.finalize())))
        })
        .await?
    }

    /// The file's `size` bytes as a request body of exactly that length.
    pub(crate) fn body(self) -> reqwest::Body {
        use tokio::io::AsyncReadExt as _;
        let reader = tokio::fs::File::from_std(self.file).take(self.size);
        let chunks = futures::stream::unfold(reader, |mut reader| async move {
            let mut buffer = vec![0u8; 256 * 1024];
            match reader.read(&mut buffer).await {
                Ok(0) => None,
                Ok(n) => {
                    buffer.truncate(n);
                    Some((Ok::<_, std::io::Error>(buffer), reader))
                }
                Err(e) => Some((Err(e), reader)),
            }
        });
        reqwest::Body::wrap_stream(chunks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_regular_file_is_hashed_and_sent_whole_from_one_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("report.json");
        std::fs::write(&path, b"{\"a\":1}").unwrap();
        let source = UploadSource::open(&path, "application/json").unwrap();
        assert_eq!((source.name(), source.size()), ("report.json", 7));
        // Renamed away after it was opened: still the same bytes.
        std::fs::rename(&path, dir.path().join("moved")).unwrap();
        let (_, sha) = source.hashed().await.unwrap();
        assert_eq!(sha, format!("{:x}", sha2::Sha256::digest(b"{\"a\":1}")));
    }

    #[test]
    fn what_is_not_a_regular_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(UploadSource::open(dir.path(), "x/y").is_err(), "a folder");
        #[cfg(unix)]
        {
            assert!(
                UploadSource::open(Path::new("/dev/null"), "x/y").is_err(),
                "a device"
            );
            let target = dir.path().join("real");
            std::fs::write(&target, "x").unwrap();
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert!(UploadSource::open(&link, "x/y").is_err(), "a symbolic link");
        }
    }

    #[test]
    fn time_allowed_grows_with_the_file() {
        assert_eq!(upload_timeout(0), Duration::from_secs(300));
        assert!(upload_timeout(5 * 1024 * 1024 * 1024) > Duration::from_secs(5000));
        assert!(complete_timeout(5 * 1024 * 1024 * 1024) > Duration::from_secs(250));
    }
}
