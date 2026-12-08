// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for crash-safe local state for its
// clients. If your team needs expertise in files that survive a crash half way
// through a download or a copy then you can procure our services by sending
// an email to info@swedishembedded.com.
//! [`AtomicFile`](crate::AtomicFile) for a writer that streams: the same
//! hidden temporary file beside the target, the same rename that publishes
//! it and the same removal of what a failed or abandoned write left, written
//! through [`AsyncWrite`] so a download or a copy never blocks the runtime.

use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::fs::File;
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::atomic::{temp_path, Durability};

/// A file being streamed beside the one it will replace. Written through
/// [`AsyncWrite`]; [`AsyncAtomicFile::commit`] makes it the file, and dropping
/// it without a commit removes it.
pub struct AsyncAtomicFile {
    file: Option<File>,
    temp: PathBuf,
    target: PathBuf,
}

impl AsyncAtomicFile {
    /// Starts replacing `target`, creating its directory if it is missing.
    ///
    /// # Errors
    /// The directory cannot be made or the temporary file created.
    pub async fn create(target: &Path) -> io::Result<Self> {
        if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(dir).await?;
        }
        let temp = temp_path(target);
        let file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .await?;
        Ok(Self {
            file: Some(file),
            temp,
            target: target.to_path_buf(),
        })
    }

    /// Makes what was written the file, as durable as `durability` asks.
    ///
    /// # Errors
    /// The content cannot be flushed or the file renamed into place; the
    /// target is then as it was and the temporary file is removed.
    pub async fn commit(mut self, durability: Durability) -> io::Result<()> {
        let mut file = self.file.take().expect("an uncommitted file is open");
        let published = async {
            file.flush().await?;
            if durability == Durability::Durable {
                file.sync_all().await?;
            }
            drop(file);
            tokio::fs::rename(&self.temp, &self.target).await
        }
        .await;
        if published.is_err() {
            let _ = tokio::fs::remove_file(&self.temp).await;
        }
        published
    }

    fn file(self: Pin<&mut Self>) -> Pin<&mut File> {
        let this = self.get_mut();
        Pin::new(this.file.as_mut().expect("an uncommitted file is open"))
    }
}

impl AsyncWrite for AsyncAtomicFile {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.file().poll_write(cx, buf)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.file().poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.file().poll_shutdown(cx)
    }
}

impl Drop for AsyncAtomicFile {
    fn drop(&mut self) {
        // One unlink, not worth a task: a drop may run with no runtime left.
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_streamed_file_is_replaced_whole_and_its_directory_made() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/b/clip.mp4");
        for (content, durability) in [
            (&b"one"[..], Durability::Durable),
            (&b"two"[..], Durability::ProcessCrash),
        ] {
            let mut out = AsyncAtomicFile::create(&file).await.unwrap();
            out.write_all(content).await.unwrap();
            out.commit(durability).await.unwrap();
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(names(file.parent().unwrap()), ["clip.mp4"]);
    }

    #[tokio::test]
    async fn an_abandoned_write_leaves_the_old_file_and_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("kept.mp4");
        std::fs::write(&file, b"old").unwrap();
        let mut half = AsyncAtomicFile::create(&file).await.unwrap();
        half.write_all(b"half of the new").await.unwrap();
        assert_eq!(names(dir.path()).len(), 2, "the write is in progress");
        drop(half);
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["kept.mp4"]);
    }

    #[tokio::test]
    async fn a_commit_that_cannot_rename_removes_its_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file should be: the rename fails.
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        let mut out = AsyncAtomicFile::create(&blocked).await.unwrap();
        out.write_all(b"new").await.unwrap();
        assert!(out.commit(Durability::Durable).await.is_err());
        assert_eq!(names(dir.path()), ["blocked"]);
    }

    #[tokio::test]
    async fn two_streams_in_flight_never_share_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        let mut a = AsyncAtomicFile::create(&file).await.unwrap();
        let mut b = AsyncAtomicFile::create(&file).await.unwrap();
        a.write_all(b"a").await.unwrap();
        b.write_all(b"b").await.unwrap();
        a.commit(Durability::ProcessCrash).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"a");
        b.commit(Durability::ProcessCrash).await.unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"b");
        assert_eq!(names(dir.path()), ["f"]);
    }
}
