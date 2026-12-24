// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for long agent runs that survive
// the machine they run on restarting, without repeating finished work, for
// its clients. If your team needs expertise in crash-safe, resumable agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The record a conversation's loop keeps of itself while a run has not
//! ended (`sessions::KeptLoop`): written at every step boundary the run
//! hands over, so a host that dies resumes from the last one (RUN-8).
//!
//! One [`Keeper`] is shared by the conversation's loop and the tasks that
//! drive its runs; the record is the single copy and every change to it is
//! written before the change is relied on.

use std::sync::{Arc, Mutex, PoisonError};

use sven_sdk::harness_plan::HarnessBundle;
use sven_sdk::HarnessCheckpoint;
use uuid::Uuid;

use crate::sessions::{KeptLoop, KeptRun, SessionStore};

/// The kept loop of one conversation.
#[derive(Clone)]
pub(in crate::host) struct Keeper {
    store: SessionStore,
    session: Uuid,
    kept: Arc<Mutex<KeptLoop>>,
    /// Told after each change is written: a test waits on it, not on the
    /// clock, for the record to be what it expects.
    written: Arc<tokio::sync::Notify>,
}

impl Keeper {
    pub(in crate::host) fn new(
        store: SessionStore,
        session: Uuid,
        kept: KeptLoop,
        written: Arc<tokio::sync::Notify>,
    ) -> Self {
        Self {
            store,
            session,
            kept: Arc::new(Mutex::new(kept)),
            written,
        }
    }

    /// Applies `change` to the record and writes it.
    fn change(&self, change: impl FnOnce(&mut KeptLoop)) {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut kept);
        if let Err(e) = self.store.save_loop(self.session, &kept) {
            tracing::warn!(
                "session {}: the loop was not kept, a restart will not resume its run: {e:#}",
                self.session
            );
        }
        self.written.notify_one();
    }

    /// The loop holds `revision` now.
    pub(in crate::host) fn revised(&self, revision: HarnessBundle) {
        self.change(|kept| kept.revision = revision);
    }

    /// A run began (or a continuation of an earlier one did).
    pub(in crate::host) fn began(&self, run: KeptRun) {
        self.change(|kept| kept.run = Some(run));
    }

    /// The run rested at `checkpoint`.
    pub(in crate::host) fn rested(&self, run: &str, checkpoint: HarnessCheckpoint) {
        self.with_run(run, |kept| kept.checkpoint = Some(checkpoint));
    }

    /// The run was suspended (`true`) or goes on (`false`).
    pub(in crate::host) fn paused(
        &self,
        run: &str,
        paused: bool,
        checkpoint: Option<HarnessCheckpoint>,
    ) {
        self.with_run(run, |kept| {
            kept.paused = paused;
            if checkpoint.is_some() {
                kept.checkpoint = checkpoint;
            }
        });
    }

    /// The run ended superseded, leaving `checkpoint` for its continuation.
    pub(in crate::host) fn superseded(&self, run: &str, checkpoint: Option<HarnessCheckpoint>) {
        self.with_run(run, |kept| {
            kept.superseded = true;
            if checkpoint.is_some() {
                kept.checkpoint = checkpoint;
            }
        });
    }

    /// The run ended for good; nothing of it is resumed.
    pub(in crate::host) fn ended(&self, run: &str) {
        self.change(|kept| {
            if kept.run.as_ref().is_some_and(|r| r.id == run) {
                kept.run = None;
            }
        });
    }

    fn with_run(&self, run: &str, change: impl FnOnce(&mut KeptRun)) {
        self.change(|kept| {
            if let Some(kept_run) = kept.run.as_mut().filter(|r| r.id == run) {
                change(kept_run);
            }
        });
    }
}
