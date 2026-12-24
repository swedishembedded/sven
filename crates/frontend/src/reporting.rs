// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The person's "report this" (DIA-1) and its diagnosis at once, on the
//! session controller.

use sven_journal::{Body, DiagnosticKind};

use crate::controller::{diagnostician_for, SessionController};

impl SessionController {
    /// The person's "report this" (DIA-1): a `reported` flag in the
    /// conversation's journal with their `note`, naming the entry the
    /// conversation had reached, for the next diagnosis to read. Without a
    /// journal there is nowhere to keep it.
    ///
    /// # Errors
    ///
    /// The session has no journal, or it cannot be written.
    pub async fn report(&self, note: String) -> std::io::Result<()> {
        let Some(journal) = self.options().journal.clone() else {
            return Err(std::io::Error::other(
                "this conversation keeps no journal to report into",
            ));
        };
        tokio::task::spawn_blocking(move || {
            let thread = journal.thread();
            let last = journal
                .entries()?
                .iter()
                .rev()
                .find(|e| e.thread == thread)
                .map(sven_journal::Entry::id);
            let detail = if note.trim().is_empty() {
                "the person reported this conversation".to_string()
            } else {
                note
            };
            journal
                .record(Body::DiagnosticFlag {
                    flag: DiagnosticKind::Reported,
                    detail,
                    refs: last.into_iter().collect(),
                })
                .map(drop)
        })
        .await
        .map_err(std::io::Error::other)?
    }

    /// Starts an analysis now, when diagnostics are on and flags wait: after
    /// [`Self::report`] while no turn runs, so the person need not wait for
    /// the next turn's end. Never call it during a turn.
    pub fn diagnose_now(&self) {
        if let Some(journal) = &self.options().journal {
            if let Some(diagnostician) = diagnostician_for(self.options(), self.spec(), journal) {
                diagnostician.idle();
            }
        }
    }
}
