// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A harness run's journal: every event the run publishes passes through
//! [`RunEvents`], which hands what the journal keeps to one writer task in
//! the order the run published it, and then to the run's observers.

use sven_journal::Journal;
use sven_vocab::SessionEvent;
use tokio::sync::{broadcast, mpsc};

use super::run::{HarnessOutcome, HarnessRun};
use crate::error::CallError;
use crate::run::RunOptions;

/// The run's event stream: its live observers, and its journal writer while
/// the run executes with one.
pub(crate) struct RunEvents {
    live: broadcast::Sender<SessionEvent>,
    /// Unbounded so a slow disk never holds the run up or drops an entry;
    /// only events the journal keeps are queued (no deltas, no progress), so
    /// it grows with what the journal will hold anyway.
    journal: Option<mpsc::UnboundedSender<SessionEvent>>,
}

impl Default for RunEvents {
    fn default() -> Self {
        Self {
            live: broadcast::channel(256).0,
            journal: None,
        }
    }
}

impl RunEvents {
    /// A receiver of the live stream.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.live.subscribe()
    }

    /// Publishes `event`: journaled first (when the run has a journal and
    /// the journal keeps it), then to whoever observes.
    pub(crate) fn send(&self, event: SessionEvent) {
        if let Some(journal) = &self.journal {
            if Journal::journals(&event) {
                let _ = journal.send(event.clone());
            }
        }
        let _ = self.live.send(event);
    }
}

impl HarnessRun {
    /// Records the run in `journal`: its start, each step and attempt, each
    /// gate's verdict, what it published, how it ended, and the messages and
    /// tool calls of its kernel session. Every entry is written by the time
    /// [`Self::execute`] returns. To have each step execution name where it
    /// ran, give the journal its environment first
    /// ([`Journal::in_environment`]).
    #[must_use]
    pub fn with_journal(mut self, journal: Journal) -> Self {
        self.journal = Some(journal);
        self
    }

    /// Runs the harness to a terminal outcome or a bound.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the run already executed;
    /// [`CallError::Infrastructure`] when the kernel session could not be
    /// built or died without the machine reporting an outcome.
    pub async fn execute(&mut self, bounds: RunOptions) -> Result<HarnessOutcome, CallError> {
        let Some(journal) = self.journal.clone() else {
            return self.execute_unjournaled(bounds).await;
        };
        let (queue, mut queued) = mpsc::unbounded_channel::<SessionEvent>();
        self.events.journal = Some(queue);
        let writer = tokio::spawn(async move {
            while let Some(event) = queued.recv().await {
                let journal = journal.clone();
                let appended =
                    tokio::task::spawn_blocking(move || journal.record_event(&event)).await;
                match appended {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => tracing::warn!("the run's journal could not be written: {e}"),
                    Err(e) => tracing::warn!("the run's journal writer stopped: {e}"),
                }
            }
        });
        let result = self.execute_unjournaled(bounds).await;
        // Dropping the queue lets the writer finish what is queued and end.
        self.events.journal = None;
        if let Err(e) = writer.await {
            tracing::warn!("the run's journal writer stopped: {e}");
        }
        result
    }
}
