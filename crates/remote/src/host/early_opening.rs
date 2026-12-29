// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agents that answer at once
// instead of loading their tools while a person waits, for its clients. If
// your team needs expertise in responsive agent hosting then you can procure
// our services by sending an email to info@swedishembedded.com.

//! A conversation's session opens when the host learns of the conversation,
//! not at its first message (SL-SPEC-012 RSP-13). Opening builds the
//! project's context and waits for the tool servers' answers; done on a
//! worker task while the conversation is still empty, the first message
//! finds the session ready, and still waits for it when it is not.
//!
//! The actor holds at most one opening. Whoever needs the session
//! ([`SessionActor::ensure_controller`]) awaits that opening, or starts one
//! when there is none: the session is opened once, and a message never starts
//! a second opening beside a running one. An opening that failed reports its
//! reason to the first message that needs the session; the next one starts a
//! new opening.

use sven_model_drivers::ModelConfig;
use tokio::task::JoinHandle;

use super::opening::{Opened, OpeningJob};
use super::SessionActor;

/// An opening running on a worker task. Dropping it stops the task.
pub(super) struct EarlyOpening {
    task: JoinHandle<anyhow::Result<Opened>>,
}

impl EarlyOpening {
    fn spawn(job: OpeningJob) -> Self {
        Self {
            task: tokio::spawn(job.run()),
        }
    }

    /// What the opening made, once it has finished.
    async fn finish(mut self) -> anyhow::Result<Opened> {
        // `&mut` keeps the handle in `self`, so the drop below still stops
        // the task if this future is dropped first.
        match (&mut self.task).await {
            Ok(result) => result,
            Err(e) => Err(anyhow::anyhow!("opening the session stopped: {e}")),
        }
    }
}

impl Drop for EarlyOpening {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl SessionActor {
    /// Starts opening the session on a worker task, when none is open or
    /// opening and a model is chosen. Without a model the opening starts when
    /// one is chosen. A conversation that cannot be prepared is left to its
    /// first message, which reports why.
    pub(super) async fn start_opening(&mut self) {
        if self.closed || self.controller.is_some() || self.opening.is_some() {
            return;
        }
        let Some(model) = self.chosen_model() else {
            return;
        };
        if let Err(e) = self.begin_opening(model).await {
            tracing::debug!("session {}: not opened early: {e:#}", self.id);
        }
    }

    async fn begin_opening(&mut self, model: ModelConfig) -> anyhow::Result<()> {
        let job = self.prepare_opening(model).await?;
        self.opening = Some(EarlyOpening::spawn(job));
        Ok(())
    }

    /// Lets go of an opening that no longer fits the conversation (its
    /// history was replaced or cleared); the session it was making is
    /// dropped.
    pub(super) fn drop_opening(&mut self) {
        self.opening = None;
    }

    /// The live session, opened if there is none: waits for the opening that
    /// runs, or starts and awaits one. The wait is bounded by the opening
    /// itself (the tool servers' bound, `MCP_TOOLS_WAIT_MS`).
    ///
    /// # Errors
    ///
    /// No model is chosen, or the session cannot be opened.
    pub(super) async fn ensure_controller(&mut self) -> anyhow::Result<()> {
        if self.controller.is_some() {
            return Ok(());
        }
        if self.opening.is_none() {
            let model = self.model_config()?;
            self.begin_opening(model).await?;
        }
        let Some(opening) = self.opening.take() else {
            anyhow::bail!("the session is not opening");
        };
        let opened = opening.finish().await?;
        self.controller = Some(self.adopt(opened));
        Ok(())
    }

    /// Whether the session is opening on a worker task, and its conversation
    /// is not yet the session's.
    pub(super) fn is_opening(&self) -> bool {
        self.opening.is_some()
    }
}
