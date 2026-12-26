// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent's first
// answer without waiting on a service for what it already has for its
// clients. If your team needs expertise in MCP integrations then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The skills of one server, kept for the sessions of one host.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;

use crate::McpManager;

/// The skills one server offers ([`crate::served_skills`]), written into one
/// directory and kept for the sessions of one host.
///
/// Reading them costs the server one request per file, and a host that opens
/// a session per conversation would read the same files for each. The host
/// owns one `ServedSkills` and hands a clone to every session it opens:
/// within `reuse` of the last read, a session finds the skills already
/// written; sessions that start together share one read (the lock is held
/// across it, which also keeps two reads from replacing the directory at
/// once); after `reuse` the next session reads again, so what the server
/// stopped offering is gone from then on. A read that failed is not kept. A
/// `reuse` of nothing reads for every session, as a one-shot run does.
///
/// The window is the time a skill the person withdrew stays listed to
/// sessions that open meanwhile; the server still refuses to read it.
#[derive(Clone)]
pub struct ServedSkills {
    dir: PathBuf,
    reuse: Duration,
    last: Arc<tokio::sync::Mutex<Option<Read>>>,
}

/// The last read that succeeded.
struct Read {
    at: tokio::time::Instant,
    files: usize,
}

impl ServedSkills {
    /// Skills written into `dir`, reused for `reuse` after each read.
    #[must_use]
    pub fn new(dir: PathBuf, reuse: Duration) -> Self {
        Self {
            dir,
            reuse,
            last: Arc::default(),
        }
    }

    /// The directory the skills are written into.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Makes sure the skills `server` offers are in [`Self::dir`]: reads them
    /// unless they were read within the reuse window. How many files there
    /// are.
    ///
    /// # Errors
    ///
    /// The server is not connected, or its skills could not be read; the
    /// directory is then as it was.
    pub async fn ensure(&self, manager: &McpManager, server: &str) -> Result<usize> {
        let mut last = self.last.lock().await;
        if let Some(read) = last.as_ref().filter(|read| read.at.elapsed() < self.reuse) {
            return Ok(read.files);
        }
        let files = manager.sync_served_skills(server, &self.dir).await?;
        *last = Some(Read {
            at: tokio::time::Instant::now(),
            files,
        });
        Ok(files)
    }
}
