// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The records a run leaves for its host to keep: its ATIF trajectory and the
//! audit log of its episode, and the run's end held back until the host has
//! kept them, so the `run_ended` entry the host writes can name them.
//!
//! Swedish Embedded AB implements solutions for keeping complete, verifiable
//! records of agent runs, for its clients. If your team needs expertise in
//! auditable agent execution then you can procure our services by sending an
//! email to info@swedishembedded.com.

use super::run::HarnessRun;
use super::scratchpad::AUDIT_FILE;

/// What a run that executed leaves, as bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunRecords {
    /// The run's ATIF trajectory, as JSON ([`HarnessRun::trajectory`]).
    pub trajectory: Option<Vec<u8>>,
    /// The audit log the run's kernel wrote (JSON lines), as it stands.
    pub audit: Option<Vec<u8>>,
}

impl HarnessRun {
    /// Has the run journal everything but its end: the `run_ended` its trace
    /// reaches is held back for the host to write ([`Self::take_run_end`]),
    /// once it has kept the run's records and can name them in it. A host
    /// that holds the end writes it, or the journal never shows the run
    /// ended. Without a journal it changes nothing.
    #[must_use]
    pub fn hold_run_end(mut self) -> Self {
        self.events.hold_end();
        self
    }

    /// The `run_ended` [`Self::hold_run_end`] held back, once the run
    /// executed; `None` when its trace reached no end (a suspended run) or
    /// it was taken already.
    pub fn take_run_end(&mut self) -> Option<sven_journal::Body> {
        self.events.take_held_end()
    }

    /// The run's records, once it executed: its trajectory (`None` before)
    /// and its audit log (`None` when the run wrote none). A run suspended
    /// and resumed appends to the same audit log.
    #[must_use]
    pub fn records(&self) -> RunRecords {
        let trajectory = self
            .trajectory()
            .and_then(|trajectory| serde_json::to_vec(&trajectory).ok());
        let audit = self
            .run_values
            .scratchpad
            .as_ref()
            .map(|dir| {
                self.engine
                    .audit_log_or(std::path::Path::new(dir).join(AUDIT_FILE))
            })
            .and_then(|path| std::fs::read(path).ok());
        RunRecords { trajectory, audit }
    }
}
