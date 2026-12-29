// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for watching long-running agent
// workflows for its clients. If your team needs expertise in observable agent
// harnesses then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a harness run shows to a host that watches it: its session events,
//! its id, its lifecycle trace and the checkpoint a bound left.

use sven_harness_runtime::TraceRecord;
use sven_vocab::SessionEvent;
use tokio::sync::broadcast;

use super::{HarnessCheckpoint, HarnessRun};

impl HarnessRun {
    /// Subscribes to the session events the run's kernel publishes.
    pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    /// The id this run's events are published under. A resumed run keeps
    /// the id its checkpoint carried, so its two episodes' events read as
    /// one run's.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Subscribes to the run's structured lifecycle trace: one record per
    /// completed step, retry, child, join and failure, in order. A resumed
    /// run's stream continues after the records its checkpoint carried.
    pub fn subscribe_trace(&self) -> broadcast::Receiver<TraceRecord> {
        self.trace_tx.subscribe()
    }

    /// The checkpoint of a run that a bound stopped, after
    /// [`Self::execute`].
    ///
    /// [`super::Harness::resume`] continues it under the same program.
    #[must_use]
    pub fn checkpoint(&self) -> Option<HarnessCheckpoint> {
        self.checkpoint.clone()
    }
}
