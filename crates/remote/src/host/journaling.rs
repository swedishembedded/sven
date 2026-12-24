// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! What a session does with its conversation's journal: opens it (after the
//! handshake with the server, [`super::journals`]), records what the host
//! did with each command, appends the server's facts, and has the uploader
//! send its entries before it reports a turn's end.

use super::upload::Upload;
use super::SessionActor;

impl SessionActor {
    /// The conversation's journal, opened on first use, written as this
    /// host run. One that cannot be opened (another process writes it) is
    /// reported, and the session runs without one.
    pub(super) async fn journal(&mut self) -> Option<sven_journal::Journal> {
        if self.journal.is_none() {
            self.journal = self.context.journals.open(self.id).await;
        }
        self.journal.clone()
    }

    /// Records in the journal what the host did with the server's command
    /// being handled (the input answered as `self.asking`): accepted, or
    /// refused for `refused`. The entry names that answer.
    pub(super) async fn journal_command(&mut self, command: &str, refused: Option<&str>) {
        let Some(journal) = self.journal().await else {
            return;
        };
        let request_id = self.asking.clone().unwrap_or_default();
        let answer = self.asking.clone();
        let command = command.to_string();
        let body = match refused {
            None => sven_journal::Body::CommandAccepted {
                request_id,
                command,
                state: None,
            },
            Some(reason) => sven_journal::Body::CommandRefused {
                request_id,
                command,
                reason: reason.to_string(),
                state: None,
            },
        };
        record(move || journal.record_in_answer(body, answer).map(drop)).await;
        self.journal_due().await;
    }

    /// Appends the facts the server decided, as it wrote them, and has them
    /// uploaded back. Only the server's own facts are taken.
    pub(super) async fn append_facts(&mut self, facts: Vec<sven_journal::Fact>) {
        let (theirs, others): (Vec<_>, Vec<_>) = facts
            .into_iter()
            .partition(|fact| fact.writer.kind == sven_journal::WriterKind::Server);
        if !others.is_empty() {
            tracing::warn!(
                "session {}: {} journal fact(s) the server did not write are not taken",
                self.id,
                others.len()
            );
        }
        let Some(journal) = self.journal().await else {
            return;
        };
        record(move || journal.append_facts(theirs).map(drop)).await;
        self.journal_due().await;
    }

    /// Has the uploader send the journal's new entries before anything this
    /// session queues after.
    pub(super) async fn journal_due(&self) {
        if self.journal.is_some() {
            let _ = self.context.uploads.send(Upload::Journal(self.id)).await;
        }
    }
}

/// Runs one journal write off the async workers; a failure is reported and
/// the session goes on.
async fn record(write: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
    match tokio::task::spawn_blocking(write).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("the conversation journal could not be written: {e}"),
        Err(e) => tracing::warn!("the conversation journal writer stopped: {e}"),
    }
}
