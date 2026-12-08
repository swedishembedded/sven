// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for crash-safe local state for its
// clients. If your team needs expertise in files that survive a crash half way
// through a write then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Replacing a file so that a reader, or a crash, sees the old file or the
//! new one and never part of either: the one way sven writes a file whole.
//!
//! The new content goes to a hidden file beside the target, named for this
//! process and this write so no two writers share one, and a `rename` makes
//! it the file. A write that fails removes its temporary file.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What a replaced file must survive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Durability {
    /// A crash of the machine: the content is flushed to the disk (`fsync`)
    /// before the rename publishes it, so after a power loss the file is
    /// the old one or the new one. For a record that is read back: a
    /// checkpoint, a trajectory, a setting, a secret.
    Durable,
    /// A crash of the process only: the rename is atomic, but the content
    /// may still be in the page cache when the machine stops, and the file
    /// may then be empty or short. For a cache that is cheaper to rebuild
    /// than to `fsync` on every write.
    ProcessCrash,
}

/// A file being written beside the one it will replace. Written through
/// [`Write`]; [`AtomicFile::commit`] makes it the file, and dropping it
/// without a commit removes it.
pub struct AtomicFile {
    file: Option<File>,
    temp: PathBuf,
    target: PathBuf,
}

impl AtomicFile {
    /// Starts replacing `target`, creating its directory if it is missing.
    ///
    /// # Errors
    /// The directory cannot be made or the temporary file created.
    pub fn create(target: &Path) -> io::Result<Self> {
        Self::open(target, None)
    }

    /// As [`AtomicFile::create`], for a file only its owner may read (mode
    /// `0600` on Unix, set before any content is written).
    ///
    /// # Errors
    /// As [`AtomicFile::create`].
    pub fn create_private(target: &Path) -> io::Result<Self> {
        Self::open(target, Some(0o600))
    }

    fn open(target: &Path, mode: Option<u32>) -> io::Result<Self> {
        if let Some(dir) = target.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let temp = temp_path(target);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(mode) = mode {
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        let file = options.open(&temp)?;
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
    pub fn commit(mut self, durability: Durability) -> io::Result<()> {
        let file = self.file.take().expect("an uncommitted file is open");
        let published = (|| {
            if durability == Durability::Durable {
                file.sync_all()?;
            }
            drop(file);
            std::fs::rename(&self.temp, &self.target)
        })();
        if published.is_err() {
            let _ = std::fs::remove_file(&self.temp);
        }
        published
    }
}

impl Write for AtomicFile {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.file
            .as_mut()
            .expect("an uncommitted file is open")
            .write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file
            .as_mut()
            .expect("an uncommitted file is open")
            .flush()
    }
}

impl Drop for AtomicFile {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// Replaces `target` with `bytes`, as durable as `durability` asks.
///
/// # Errors
/// As [`AtomicFile::create`] and [`AtomicFile::commit`]; the target is
/// then as it was.
pub fn write_atomic(target: &Path, bytes: &[u8], durability: Durability) -> io::Result<()> {
    let mut file = AtomicFile::create(target)?;
    file.write_all(bytes)?;
    file.commit(durability)
}

/// `.<name>.tmp-<pid>-<n>` beside `target`: hidden from a directory listing
/// that skips dot files, and never shared by two writes in flight.
pub(crate) fn temp_path(target: &Path) -> PathBuf {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let name = target
        .file_name()
        .map_or_else(|| "file".into(), |n| n.to_string_lossy());
    let n = WRITES.fetch_add(1, Ordering::Relaxed);
    target.with_file_name(format!(".{name}.tmp-{}-{n}", std::process::id()))
}

/// The prefix of every temporary file a write to `target` uses, for a caller
/// that removes what a crashed writer left behind.
#[must_use]
pub fn temp_prefix(target: &Path) -> Option<String> {
    target
        .file_name()
        .map(|n| format!(".{}.tmp-", n.to_string_lossy()))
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

    #[test]
    fn a_file_is_replaced_whole_and_its_directory_made() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a/b/state.json");
        write_atomic(&file, b"one", Durability::Durable).unwrap();
        write_atomic(&file, b"two", Durability::ProcessCrash).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(names(file.parent().unwrap()), ["state.json"]);
    }

    #[test]
    fn a_failed_write_leaves_the_old_file_and_nothing_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file should be: the rename fails.
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("inside"), b"kept").unwrap();
        assert!(write_atomic(&blocked, b"new", Durability::Durable).is_err());
        assert_eq!(names(dir.path()), ["blocked"]);
        assert_eq!(std::fs::read(blocked.join("inside")).unwrap(), b"kept");

        let file = dir.path().join("kept.txt");
        write_atomic(&file, b"old", Durability::Durable).unwrap();
        let mut half = AtomicFile::create(&file).unwrap();
        half.write_all(b"half of the new").unwrap();
        drop(half);
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
        assert_eq!(names(dir.path()), ["blocked", "kept.txt"]);
    }

    #[test]
    fn two_writes_in_flight_never_share_a_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f");
        let mut a = AtomicFile::create(&file).unwrap();
        let mut b = AtomicFile::create(&file).unwrap();
        a.write_all(b"a").unwrap();
        b.write_all(b"b").unwrap();
        a.commit(Durability::ProcessCrash).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"a");
        b.commit(Durability::ProcessCrash).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"b");
        assert_eq!(names(dir.path()), ["f"]);
        assert!(temp_prefix(&file).is_some_and(|p| p == ".f.tmp-"));
    }

    #[cfg(unix)]
    #[test]
    fn a_private_file_is_its_owners_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("secret");
        let mut f = AtomicFile::create_private(&file).unwrap();
        f.write_all(b"key").unwrap();
        f.commit(Durability::Durable).unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
