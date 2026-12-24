// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for long agent runs that survive
// the machine they run on restarting, without repeating finished work, for
// its clients. If your team needs expertise in crash-safe, resumable agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a conversation's loop keeps durably beside its conversation
//! (`<session id>.loop.json`, owner-only, replaced atomically): the
//! revision the host holds and, while a run has not ended, the run: its id,
//! its revision, and the checkpoint it last rested at. A host that restarts
//! resumes the run from it under the same run id (SL-SPEC-002 RUN-8); a run
//! that waited for a person, or for a decision on an uncertain task, waits
//! again.

use serde::{Deserialize, Serialize};
use sven_sdk::harness_plan::HarnessBundle;
use sven_sdk::HarnessCheckpoint;
use uuid::Uuid;

use super::{remove, SessionStore};

/// The loop of one conversation, as kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeptLoop {
    /// The model the conversation named: a restarted host has no one to ask.
    pub model: Option<String>,
    /// The thread of the conversation's journal the runs write to.
    pub thread: String,
    /// The latest revision: the one a run starts from and edits apply to.
    pub revision: HarnessBundle,
    /// The run that has not ended.
    pub run: Option<KeptRun>,
}

/// A run that has not ended.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeptRun {
    pub id: String,
    /// The revision the run is of: older than the loop's when an edit
    /// superseded it and the run that continues it has not started yet.
    pub revision: HarnessBundle,
    /// What a fresh run is started on when none was checkpointed.
    pub inputs: serde_json::Value,
    /// The runs this one continued, oldest first.
    #[serde(default)]
    pub earlier_runs: Vec<String>,
    /// Where the run last rested; `None` before its first step.
    pub checkpoint: Option<HarnessCheckpoint>,
    /// Suspended by a person: stays suspended after a restart.
    #[serde(default)]
    pub paused: bool,
    /// Ended superseded: what is left is `checkpoint`, for the run that
    /// continues it.
    #[serde(default)]
    pub superseded: bool,
}

impl SessionStore {
    fn loop_file(&self, session: Uuid) -> std::path::PathBuf {
        self.dir.join(format!("{session}.loop.json"))
    }

    /// The loop kept for `session`, if any. A file that cannot be read is
    /// reported and treated as absent.
    #[must_use]
    pub fn load_loop(&self, session: Uuid) -> Option<KeptLoop> {
        let path = self.loop_file(session);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
            Err(e) => {
                tracing::warn!("{}: {e}", path.display());
                return None;
            }
        };
        serde_json::from_str(&text)
            .map_err(|e| tracing::warn!("{} is not a kept loop ({e})", path.display()))
            .ok()
    }

    /// Keeps `kept` as `session`'s loop, replacing what was kept.
    ///
    /// # Errors
    ///
    /// The directory cannot be made or the file written.
    pub fn save_loop(&self, session: Uuid, kept: &KeptLoop) -> anyhow::Result<()> {
        sven_config::write_private(&self.loop_file(session), &serde_json::to_string(kept)?)
    }

    /// Forgets the loop kept for `session`.
    ///
    /// # Errors
    ///
    /// The file exists but cannot be removed.
    pub fn forget_loop(&self, session: Uuid) -> anyhow::Result<()> {
        remove(&self.loop_file(session))
    }

    /// The sessions whose kept loop has a run that has not ended: the ones a
    /// restarted host resumes.
    #[must_use]
    pub fn unfinished_loops(&self) -> Vec<Uuid> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut sessions: Vec<Uuid> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let id = Uuid::parse_str(name.strip_suffix(".loop.json")?).ok()?;
                self.load_loop(id)?.run.map(|_| id)
            })
            .collect();
        sessions.sort();
        sessions
    }
}
