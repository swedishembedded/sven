// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A session's journal, written where its events pass: between the kernel
//! and the surface. Every surface that opens its session through the
//! [`SessionController`](crate::SessionController) and gives it a journal
//! gets the same record, written the same way.

use std::sync::OnceLock;

use sven_journal::{Body, Journal, Writer};
use sven_machines::AgentEvent;
use tokio::sync::mpsc;

/// How many events wait between the kernel and the journal before the
/// kernel is held up: the same backpressure the surface's own channel gives.
const TEE_CAPACITY: usize = 256;

/// Who this process is as a journal's writer: one host run, fresh each time
/// the process starts.
#[must_use]
pub fn host_writer() -> Writer {
    static RUN: OnceLock<String> = OnceLock::new();
    Writer::host(
        RUN.get_or_init(|| uuid::Uuid::new_v4().to_string())
            .as_str(),
    )
}

/// The journal of `conversation` (a terminal, headless or editor session's
/// id) under `root`, written as this process. A journal that cannot be
/// opened (another process writes it, the id cannot name one) is reported,
/// and the session runs without one.
#[must_use]
pub fn open_in(root: &std::path::Path, conversation: &str) -> Option<Journal> {
    Journal::open(root, conversation, host_writer())
        .map_err(|e| tracing::warn!("conversation {conversation}: no journal: {e}"))
        .ok()
}

/// Where the local surfaces (the terminal, headless runs, editor sessions)
/// keep their conversations' journals: the session store's journal
/// directory (`sven_session_store::journal_dir`).
#[must_use]
pub fn local_root() -> std::path::PathBuf {
    sven_session_store::journal_dir()
}

/// A sender for the kernel's events that records what each adds to
/// `journal`, then passes it on to `surface` in the same order. An entry is
/// written before the surface sees its event, so a surface that reads the
/// journal back after an event finds it there. When the surface has gone the
/// events are still journaled until the kernel stops sending.
pub(crate) fn tee(journal: Journal, surface: mpsc::Sender<AgentEvent>) -> mpsc::Sender<AgentEvent> {
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(TEE_CAPACITY);
    tokio::spawn(async move {
        let mut forwarding = true;
        while let Some(event) = rx.recv().await {
            if Journal::journals(&event) {
                let journal = journal.clone();
                let observed = event.clone();
                record(move || journal.record_event(&observed).map(drop)).await;
            }
            if forwarding && surface.send(event).await.is_err() {
                forwarding = false;
            }
        }
    });
    tx
}

/// Appends `body` to `journal`, off the async workers; a failure is
/// reported and the caller goes on.
pub async fn record_body(journal: &Journal, body: Body) {
    let journal = journal.clone();
    record(move || journal.record(body).map(drop)).await;
}

/// Runs one append (blocking file I/O that ends in an `fsync`) off the
/// async workers. A failure is reported and the session goes on: the
/// journal is the record of the conversation, not a gate on it.
pub(crate) async fn record(append: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
    match tokio::task::spawn_blocking(append).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("the conversation journal could not be written: {e}"),
        Err(e) => tracing::warn!("the conversation journal writer stopped: {e}"),
    }
}
