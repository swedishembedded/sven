// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for storing streams of unknown
// length by their content, for its clients. If your team needs expertise in
// crash-safe content-addressed storage then you can procure our services by
// sending an email to info@swedishembedded.com.
//! A payload written before its digest is known.
//!
//! ```text
//! <root>/<conversation>/spool/<process>-<time>-<n>
//! ```
//!
//! It is on the file system of the conversation's payloads, so it becomes
//! one by a rename. Its writer holds a lock on it for as long as it is a
//! spool: one that nobody holds was left by a process that was killed, and
//! is removed when a journal is opened ([`sweep`], [`sweep_root`]).

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

const SPOOL_DIR: &str = "spool";

/// How much is hashed at a time.
const DIGEST_STEP: usize = 256 * 1024;

/// A payload being written: text, so bytes that are not UTF-8 are written as
/// the replacement character, as every view of an output shows them.
pub(crate) struct Spool {
    file: SpoolFile,
    /// The bytes of a character that has not fully arrived.
    partial: Vec<u8>,
    /// Read back from the file, behind the writing.
    digest: Sha256,
    digested: u64,
}

/// A whole payload that has no place yet. Dropped, it is removed.
pub(crate) struct SpoolFile {
    /// Open and locked while it is a spool.
    file: File,
    path: PathBuf,
    pub(crate) bytes: u64,
    pub(crate) digest: String,
    placed: bool,
}

impl SpoolFile {
    /// Makes it the file `target`, on the same file system.
    pub(crate) fn place(mut self, target: &Path) -> io::Result<()> {
        // Renamed before the lock goes, or it could be swept in between.
        std::fs::rename(&self.path, target)?;
        self.placed = true;
        Ok(())
    }
}

impl Drop for SpoolFile {
    fn drop(&mut self) {
        if !self.placed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

impl Spool {
    /// A new spool of the conversation kept in `dir`, which must exist: a
    /// conversation deleted in the meantime does not come back.
    pub(crate) fn create(dir: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = dir.join(SPOOL_DIR);
        make_dir(&dir)?;
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let path = dir.join(format!(
                "{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            // Appending, so reading back for the digest never moves where
            // the next bytes go.
            let file = OpenOptions::new()
                .create_new(true)
                .append(true)
                .read(true)
                .open(&path)?;
            // Swept between the two calls: it is gone, take another.
            if file.try_lock().is_err() {
                continue;
            }
            return Ok(Self {
                file: SpoolFile {
                    file,
                    path,
                    bytes: 0,
                    digest: String::new(),
                    placed: false,
                },
                partial: Vec::new(),
                digest: Sha256::new(),
                digested: 0,
            });
        }
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let joined;
        let bytes = if self.partial.is_empty() {
            bytes
        } else {
            joined = [&std::mem::take(&mut self.partial)[..], bytes].concat();
            &joined
        };
        let whole = match std::str::from_utf8(bytes) {
            Ok(_) => return self.append(bytes),
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => bytes.len() - unfinished(bytes),
        };
        self.partial = bytes[whole..].to_vec();
        self.append(String::from_utf8_lossy(&bytes[..whole]).as_bytes())
    }

    /// Appends all of `text`, or leaves the file as it was.
    fn append(&mut self, text: &[u8]) -> io::Result<()> {
        if let Err(e) = self.file.file.write_all(text) {
            self.file.file.set_len(self.file.bytes)?;
            return Err(e);
        }
        self.file.bytes += text.len() as u64;
        Ok(())
    }

    pub(crate) fn digest_behind(&self) -> bool {
        self.digested < self.file.bytes
    }

    /// Hashes the next [`DIGEST_STEP`] bytes of what is written.
    pub(crate) fn digest_some(&mut self) -> io::Result<()> {
        let left = usize::try_from(self.file.bytes - self.digested).unwrap_or(usize::MAX);
        let mut step = vec![0; left.min(DIGEST_STEP)];
        self.file.file.seek(SeekFrom::Start(self.digested))?;
        self.file.file.read_exact(&mut step)?;
        self.digest.update(&step);
        self.digested += step.len() as u64;
        Ok(())
    }

    /// The whole payload with its digest, durable.
    pub(crate) fn finish(mut self) -> io::Result<SpoolFile> {
        if !std::mem::take(&mut self.partial).is_empty() {
            self.append("\u{fffd}".as_bytes())?;
        }
        // The disk works while the rest is hashed.
        let file = self.file.file.try_clone()?;
        let flushing = std::thread::spawn(move || file.sync_data());
        let digested = loop {
            if !self.digest_behind() {
                break Ok(());
            }
            if let Err(e) = self.digest_some() {
                break Err(e);
            }
        };
        // The system reports a failed flush once, so this one counts.
        flushing
            .join()
            .map_err(|_| io::Error::other("the flush of an output stopped"))??;
        digested?;
        self.file.file.sync_all()?;
        self.file.digest = hex::encode(self.digest.finalize());
        Ok(self.file)
    }
}

/// How many bytes at the end of `bytes` begin a character that is not whole.
pub(crate) fn unfinished(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .rev()
        .find(|n| {
            std::str::from_utf8(&bytes[bytes.len() - n..])
                .is_err_and(|e| e.valid_up_to() == 0 && e.error_len().is_none())
        })
        .unwrap_or(0)
}

/// Makes `dir` inside a directory that must exist.
pub(crate) fn make_dir(dir: &Path) -> io::Result<()> {
    match std::fs::create_dir(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

/// Removes the spools of the conversation kept in `dir` that no process
/// writes any more.
pub(crate) fn sweep(dir: &Path) {
    let Ok(spools) = std::fs::read_dir(dir.join(SPOOL_DIR)) else {
        return;
    };
    for spool in spools.flatten() {
        let path = spool.path();
        let left = File::open(&path).is_ok_and(|file| file.try_lock().is_ok());
        if left {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// [`sweep`] of every conversation under `root`, once per process: a
/// conversation nobody opens again keeps no spool either.
pub(crate) fn sweep_root(root: &Path) {
    use std::collections::BTreeSet;
    use std::sync::{Mutex, PoisonError};
    static SWEPT: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());
    let first = SWEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(root.to_path_buf());
    if !first {
        return;
    }
    let Ok(conversations) = std::fs::read_dir(root) else {
        return;
    };
    for conversation in conversations.flatten() {
        sweep(&conversation.path());
    }
}
