// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! A session's diagnostic fork, run while the conversation is idle
//! (SL-SPEC-002 DIA-2), and the person's "report this" (DIA-1).
//!
//! Every surface that opens its session through the
//! [`SessionController`](crate::SessionController) with a journal gets it
//! alike (`controller::diagnostician_for`): the journal's tee hands each event to the [`Diagnostician`], which
//! starts an analysis when a turn ends and stops it the moment the next turn
//! shows activity, so the fork never runs during a turn. It uses the
//! session's own model (DIA-8).

use std::sync::{Arc, Mutex, PoisonError};

use sven_diagnostics::Diagnosis;
use sven_machines::AgentEvent;
use tokio::task::AbortHandle;

/// Starts and stops a session's diagnostic fork as its turns end and begin.
pub(crate) struct Diagnostician {
    diagnosis: Arc<Diagnosis>,
    running: Mutex<Option<AbortHandle>>,
}

impl Diagnostician {
    /// The fork of the session recording into `journal`, analysing with
    /// `model` (the session's own) under `mode`; the diagnosis of
    /// `diagnosis`.
    pub(crate) fn new(diagnosis: Diagnosis) -> Arc<Self> {
        Arc::new(Self {
            diagnosis: Arc::new(diagnosis),
            running: Mutex::new(None),
        })
    }

    /// Sees `event` on its way to the surface: a turn's end starts an
    /// analysis, activity of a turn stops one.
    pub(crate) fn observe(&self, event: &AgentEvent) {
        match event {
            AgentEvent::TurnComplete | AgentEvent::Aborted { .. } => self.idle(),
            AgentEvent::TextDelta(_)
            | AgentEvent::ThinkingDelta(_)
            | AgentEvent::ToolCallStarted(_)
            | AgentEvent::ReplyFiled(_)
            | AgentEvent::ModelWaiting { .. } => self.busy(),
            AgentEvent::Transition { to, .. } if !to.contains("Idle") => self.busy(),
            _ => {}
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<AbortHandle>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts an analysis, unless one runs. It reads the flags the report
    /// has not read; with none it ends at once.
    pub(crate) fn idle(&self) {
        let mut running = self.lock();
        if running.as_ref().is_some_and(|task| !task.is_finished()) {
            return;
        }
        let diagnosis = Arc::clone(&self.diagnosis);
        let task = tokio::spawn(async move {
            let outcome = diagnosis.run().await;
            tracing::debug!(?outcome, "diagnosis");
        });
        *running = Some(task.abort_handle());
    }

    /// Stops a running analysis: a turn started. Its report is replaced
    /// whole only when it ends, so a stopped one leaves the report as it was
    /// and its flags wait for the next idle moment.
    fn busy(&self) {
        if let Some(task) = self.lock().take() {
            task.abort();
        }
    }
}
