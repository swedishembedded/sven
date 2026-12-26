// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! The host's conversation journals, kept with the server (capability
//! `journal`, `docs/guides/remote-control.md`).
//!
//! The host numbers each conversation's journal; the server stores each
//! entry once, only at its next number. So:
//!
//! - **Handshake.** Before the host numbers a conversation in this run, it
//!   reads the entries the server holds after the last one both are known
//!   to share ([`Journals::open`], bounded by [`HANDSHAKE`]): where they
//!   agree it adopts the server's newer ones and goes on from them; where
//!   they diverged it rebases onto them
//!   ([`sven_journal::Journal::rebase`]). A server it cannot reach does not
//!   hold the session up: it numbers on, and the uploader reconciles later.
//! - **Upload.** The uploader sends what the server lacks
//!   ([`Journals::sync`]), from the journal file itself: an entry is kept
//!   on the machine until the server confirms it, so nothing is lost while
//!   the server is away (RUN-7). The receipt decides what happens next:
//!   stored (move on), `gap` (send again from the server's head),
//!   `conflict` (read the server's entries and rebase), `not_decided` (the
//!   server will never take that fact: rebase without it and flag it); a
//!   reason this release does not know, or a conversation the receipt does
//!   not name (it runs elsewhere now), ends the upload of that conversation
//!   for the run. A server that keeps no journals ends it for the run.
//! - **What both share** is kept per conversation beside its journal
//!   (`uploaded`, the highest number known to be the same in both), so a
//!   restarted host compares only what came after.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use sven_control::remote::{JournalBatch, RefusalReason};
use sven_journal::{Body, DiagnosticKind, Journal, RawEntry, Writer};
use uuid::Uuid;

use crate::client::{EnvironmentTaken, JournalRead, JournalUnavailable, RemoteClient};

/// The longest a session's first use in a run waits for the server's
/// entries before it numbers on without them.
pub(super) const HANDSHAKE: Duration = Duration::from_secs(10);
/// The most entries one upload carries (the server takes 2000).
const BATCH_ENTRIES: usize = 500;
/// The most bytes of entries one upload carries (the server takes 16 MiB).
const BATCH_BYTES: usize = 8 * 1024 * 1024;
/// The most pages of the server's entries one handshake reads (500 each).
const MAX_PAGES: usize = 200;
/// How many receipts one sync acts on before it leaves the rest for later:
/// each `gap`, `conflict` or `not_decided` costs a round.
const ROUNDS: usize = 6;
/// The file beside a journal naming the highest number it shares with the
/// server.
const UPLOADED: &str = "uploaded";

/// Where one conversation's journal stands with the server in this run.
#[derive(Debug, Default)]
struct Standing {
    /// The server's head as last read, once the handshake ran this run.
    head: Option<u64>,
    /// The upload of this conversation ended for the run.
    ended: bool,
}

#[derive(Default)]
struct State {
    /// The journals open in this run, by conversation.
    open: HashMap<Uuid, Journal>,
    standing: HashMap<Uuid, Standing>,
    /// Conversations with entries the server may lack.
    pending: HashSet<Uuid>,
    /// The upload numbers batches from 1 within the run.
    batch: u64,
    /// The server keeps no journals from this host: nothing is sent.
    off: bool,
}

/// Every conversation journal of this host, and their standing with the
/// server.
pub(crate) struct Journals {
    root: PathBuf,
    writer: Writer,
    client: RemoteClient,
    run: Uuid,
    state: Mutex<State>,
}

impl Journals {
    pub(crate) fn new(root: PathBuf, client: RemoteClient, run: Uuid) -> Self {
        Self {
            root,
            writer: Writer::host(run.to_string()),
            client,
            run,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Conversation `id`'s journal, opened on first use in this run after
    /// the handshake. `None` when it cannot be opened (another process
    /// writes it): the session then runs without one.
    pub(super) async fn open(&self, id: Uuid) -> Option<Journal> {
        if let Some(open) = self.state().open.get(&id) {
            return Some(open.clone());
        }
        let journal = self.opened(id).await?;
        Some(self.open_with(id, journal).await)
    }

    /// [`Self::open`] for a journal this process already holds open (a
    /// terminal's own session): the handshake, then it is uploaded from.
    pub(crate) async fn open_with(&self, id: Uuid, journal: Journal) -> Journal {
        match tokio::time::timeout(HANDSHAKE, self.reconcile(id, &journal, None)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::info!(
                "conversation {id}: numbering on before the server's journal is read: {e:#}"
            ),
            Err(_) => tracing::info!(
                "conversation {id}: the server's journal was not read in time; numbering on"
            ),
        }
        self.state().open.insert(id, journal.clone());
        journal
    }

    /// Opens `id`'s journal without the handshake.
    async fn opened(&self, id: Uuid) -> Option<Journal> {
        let (root, writer) = (self.root.clone(), self.writer.clone());
        tokio::task::spawn_blocking(move || Journal::open(&root, &id.to_string(), writer))
            .await
            .ok()?
            .map_err(|e| tracing::warn!("session {id}: no journal: {e}"))
            .ok()
    }

    /// The session let `id` go: its journal is closed once nothing is left
    /// to upload from it (the uploader opens it again when it must write).
    pub(super) fn release(&self, id: Uuid) {
        self.state().open.remove(&id);
    }

    /// `id` has entries the server may lack.
    pub(crate) fn touch(&self, id: Uuid) {
        self.state().pending.insert(id);
    }

    /// Stores `bytes` with the server as a payload of `id`'s journal under
    /// `digest`.
    ///
    /// # Errors
    ///
    /// The server keeps no journals from this host, or did not store it.
    pub(super) async fn put_payload(
        &self,
        id: Uuid,
        digest: &str,
        bytes: Vec<u8>,
    ) -> anyhow::Result<()> {
        if self.state().off {
            anyhow::bail!("the server keeps no journal from this host");
        }
        self.client.put_journal_payload(id, digest, bytes).await
    }

    /// Stores with the server the content kept apart that `entries` name,
    /// before the entries go, so the server can read each one it stores. A
    /// payload this machine no longer keeps, or the server will not store
    /// (larger than it takes), is left out with a warning: the entry still
    /// goes, naming its digest and size.
    ///
    /// # Errors
    ///
    /// The run was replaced ([`EnvironmentTaken`]), or the server could not
    /// be reached: the batch waits.
    async fn put_payloads_of(&self, id: Uuid, entries: &[RawEntry]) -> anyhow::Result<()> {
        for digest in stored_digests(entries) {
            let (root, conversation, wanted) = (self.root.clone(), id.to_string(), digest.clone());
            let bytes = tokio::task::spawn_blocking(move || {
                sven_journal::read_payload(&root, &conversation, &wanted)
            })
            .await?;
            let bytes = match bytes {
                Ok(Some(bytes)) => bytes,
                Ok(None) => {
                    tracing::warn!("conversation {id}: payload {digest} is no longer kept here; its entry goes without it");
                    continue;
                }
                Err(e) => {
                    tracing::warn!("conversation {id}: payload {digest}: {e}");
                    continue;
                }
            };
            if let Err(e) = self.put_payload(id, &digest, bytes).await {
                if e.downcast_ref::<EnvironmentTaken>().is_some() {
                    return Err(e);
                }
                if e.downcast_ref::<crate::client::ServerRefused>().is_some() {
                    tracing::warn!(
                        "conversation {id}: the server did not store payload {digest}: {e:#}"
                    );
                    continue;
                }
                return Err(e);
            }
        }
        Ok(())
    }

    /// The conversations with entries the server may lack.
    pub(super) fn pending(&self) -> Vec<Uuid> {
        let state = self.state();
        if state.off {
            return Vec::new();
        }
        state.pending.iter().copied().collect()
    }

    fn confirmed(&self, id: Uuid) -> u64 {
        std::fs::read_to_string(self.root.join(id.to_string()).join(UPLOADED))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    fn confirm(&self, id: Uuid, seq: u64) {
        if seq <= self.confirmed(id) {
            return;
        }
        let path = self.root.join(id.to_string()).join(UPLOADED);
        if let Err(e) = sven_roots::write_atomic(
            &path,
            seq.to_string().as_bytes(),
            sven_roots::Durability::Durable,
        ) {
            tracing::warn!("conversation {id}: what the server holds is not noted: {e}");
        }
    }

    fn end(&self, id: Uuid, why: &str) {
        tracing::warn!("conversation {id}: its journal is kept here only for this run: {why}");
        let mut state = self.state();
        state.standing.entry(id).or_default().ended = true;
        state.pending.remove(&id);
    }

    fn turn_off(&self, why: &str) {
        tracing::info!("journals stay on this machine for this run: {why}");
        let mut state = self.state();
        state.off = true;
        state.pending.clear();
    }

    /// Every entry the server holds for `id` after `after`, or `None` when
    /// the conversation does not run here.
    async fn server_entries(
        &self,
        id: Uuid,
        after: u64,
    ) -> anyhow::Result<Option<(u64, Vec<RawEntry>)>> {
        let mut entries: Vec<RawEntry> = Vec::new();
        let mut cursor = after;
        for _ in 0..MAX_PAGES {
            let page = match self.client.journal_page(id, cursor).await? {
                JournalRead::Page(page) => page,
                JournalRead::NotHere => return Ok(None),
            };
            let Some(last) = page.entries.last().map(|e| e.seq) else {
                return Ok(Some((page.head, entries)));
            };
            entries.extend(page.entries.into_iter().filter(|e| e.seq > cursor));
            cursor = last;
            if cursor >= page.head {
                return Ok(Some((page.head, entries)));
            }
        }
        anyhow::bail!("the server's journal of {id} is longer than this host reads at once")
    }

    /// Brings `id`'s journal onto the server's: adopts what the server has
    /// beyond it, or rebases onto the server's where the two differ, then
    /// knows the server's head. `drop` is an entry the server will never
    /// take, left out.
    async fn reconcile(
        &self,
        id: Uuid,
        journal: &Journal,
        drop: Option<u64>,
    ) -> anyhow::Result<()> {
        let confirmed = self.confirmed(id);
        let served = match self.server_entries(id, confirmed).await {
            Ok(Some(served)) => served,
            Ok(None) => {
                self.end(id, "it does not run on this host's environment");
                return Ok(());
            }
            Err(e) if e.downcast_ref::<JournalUnavailable>().is_some() => {
                self.turn_off(&format!("{e:#}"));
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let (head, server) = served;
        if server.first().is_some_and(|e| e.seq != confirmed + 1) {
            anyhow::bail!("the server's journal of {id} does not follow entry {confirmed}");
        }
        let journal = journal.clone();
        let outcome =
            tokio::task::spawn_blocking(move || -> std::io::Result<(u64, Option<String>)> {
                let local = journal.raw_entries()?;
                let mine: Vec<&RawEntry> = local.iter().filter(|e| e.seq > confirmed).collect();
                let diverges = mine
                    .iter()
                    .zip(&server)
                    .any(|(mine, theirs)| !mine.same_fact(theirs));
                if !diverges && drop.is_none() {
                    if server.len() > mine.len() {
                        journal.adopt(&server[mine.len()..])?;
                    }
                    return Ok((head, None));
                }
                let rebased = journal.rebase(confirmed, &server, drop)?;
                let note = format!(
                "this journal differed from the server's after entry {confirmed}: the server's \
                 entries are kept, {} of this host's renumbered after them, {} left out; the \
                 journal as it was is {}",
                rebased.renumbered.len(),
                rebased.dropped.len(),
                rebased.kept_aside.display()
            );
                journal.record(Body::DiagnosticFlag {
                    flag: DiagnosticKind::Error,
                    detail: note.clone(),
                    refs: Vec::new(),
                })?;
                Ok((head, Some(note)))
            })
            .await??;
        if let Some(note) = outcome.1 {
            tracing::warn!("conversation {id}: {note}");
        }
        self.confirm(id, outcome.0);
        let mut state = self.state();
        state.standing.entry(id).or_default().head = Some(outcome.0);
        state.pending.insert(id);
        Ok(())
    }

    /// The open journal of `id`, or one opened for this write and closed
    /// after; `None` while another handle holds it (try again later).
    async fn writable(&self, id: Uuid) -> Option<Journal> {
        if let Some(open) = self.state().open.get(&id) {
            return Some(open.clone());
        }
        self.opened(id).await
    }

    /// Uploads what the server lacks of `id`'s journal.
    ///
    /// # Errors
    ///
    /// The server could not be reached or refused the run
    /// ([`EnvironmentTaken`]); what is not uploaded stays pending.
    pub(super) async fn sync(&self, id: Uuid) -> anyhow::Result<()> {
        for _ in 0..ROUNDS {
            let head = {
                let state = self.state();
                if state.off {
                    return Ok(());
                }
                match state.standing.get(&id) {
                    Some(Standing { ended: true, .. }) => return Ok(()),
                    Some(Standing { head, .. }) => *head,
                    None => None,
                }
            };
            let Some(head) = head else {
                let Some(journal) = self.writable(id).await else {
                    anyhow::bail!("the journal of {id} is held elsewhere for now");
                };
                self.reconcile(id, &journal, None).await?;
                continue;
            };
            let (root, conversation) = (self.root.clone(), id.to_string());
            let local =
                tokio::task::spawn_blocking(move || sven_journal::read_raw(&root, &conversation))
                    .await??;
            let unsent = unsent(local, head);
            let Some(last) = unsent.last().map(|e| e.seq) else {
                self.state().pending.remove(&id);
                return Ok(());
            };
            self.put_payloads_of(id, &unsent).await?;
            let batch = {
                let mut state = self.state();
                state.batch += 1;
                JournalBatch {
                    run: self.run,
                    batch: state.batch,
                    entries: unsent,
                }
            };
            let receipt = match self.client.post_journal(&batch).await {
                Ok(receipt) => receipt,
                Err(e) if e.downcast_ref::<JournalUnavailable>().is_some() => {
                    self.turn_off(&format!("{e:#}"));
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            let Some(theirs) = receipt
                .conversations
                .into_iter()
                .find(|c| c.conversation == batch.entries[0].conversation)
            else {
                self.end(id, "the server says it runs elsewhere now");
                return Ok(());
            };
            self.state().standing.entry(id).or_default().head = Some(theirs.head);
            let Some(refused) = theirs.refused else {
                self.confirm(id, theirs.head.min(last));
                continue;
            };
            match refused.reason {
                RefusalReason::Gap => {}
                RefusalReason::Conflict | RefusalReason::NotDecided => {
                    let drop = (refused.reason == RefusalReason::NotDecided).then_some(refused.seq);
                    let Some(journal) = self.writable(id).await else {
                        anyhow::bail!("the journal of {id} is held elsewhere for now");
                    };
                    self.reconcile(id, &journal, drop).await?;
                }
                RefusalReason::Unknown => {
                    self.end(
                        id,
                        &format!(
                            "the server refused entry {} for a reason this host does not know",
                            refused.seq
                        ),
                    );
                    return Ok(());
                }
            }
        }
        anyhow::bail!("the journal of {id} is not yet in step with the server's")
    }

    /// Uploads every conversation in `ids` and every pending one, each
    /// until it is stored or `within` has passed; failures are retried with
    /// backoff meanwhile.
    ///
    /// # Errors
    ///
    /// The run was replaced ([`EnvironmentTaken`]): nothing more is taken.
    pub(crate) async fn sync_all(
        &self,
        ids: impl IntoIterator<Item = Uuid>,
        within: Duration,
    ) -> anyhow::Result<()> {
        for id in ids {
            self.touch(id);
        }
        let deadline = tokio::time::Instant::now() + within;
        let mut backoff = Duration::from_millis(500);
        loop {
            let mut failed = false;
            for id in self.pending() {
                if let Err(e) = self.sync(id).await {
                    if e.downcast_ref::<EnvironmentTaken>().is_some() {
                        return Err(e);
                    }
                    tracing::warn!("journal upload: {e:#}");
                    failed = true;
                }
            }
            if !failed || tokio::time::Instant::now() + backoff > deadline {
                return Ok(());
            }
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(super::MAX_BACKOFF);
        }
    }
}

/// The digests of the content kept apart (`{"form":"stored","digest"}`)
/// anywhere in `entries`' bodies.
fn stored_digests(entries: &[RawEntry]) -> std::collections::BTreeSet<String> {
    fn walk(value: &serde_json::Value, found: &mut std::collections::BTreeSet<String>) {
        match value {
            serde_json::Value::Object(map) => {
                if map.get("form").and_then(serde_json::Value::as_str) == Some("stored") {
                    if let Some(digest) = map.get("digest").and_then(serde_json::Value::as_str) {
                        found.insert(digest.to_string());
                    }
                }
                map.values().for_each(|v| walk(v, found));
            }
            serde_json::Value::Array(items) => items.iter().for_each(|v| walk(v, found)),
            _ => {}
        }
    }
    let mut found = std::collections::BTreeSet::new();
    for entry in entries {
        walk(&entry.body, &mut found);
    }
    found
}

/// The entries after `head` that fit one upload; the first always goes.
fn unsent(local: Vec<RawEntry>, head: u64) -> Vec<RawEntry> {
    let mut bytes = 0;
    let mut batch = Vec::new();
    for entry in local.into_iter().filter(|e| e.seq > head) {
        bytes += serde_json::to_vec(&entry).map_or(0, |v| v.len());
        if batch.len() == BATCH_ENTRIES || (!batch.is_empty() && bytes > BATCH_BYTES) {
            break;
        }
        batch.push(entry);
    }
    batch
}

/// Shares one [`Journals`] between the sessions and the uploader.
pub(super) type SharedJournals = Arc<Journals>;

/// Journals of a host whose server cannot be reached (port 9 discards):
/// every handshake fails at once and the session numbers on.
#[cfg(test)]
pub(super) fn offline(root: PathBuf) -> SharedJournals {
    let client = RemoteClient::new("http://127.0.0.1:9/api", "token").expect("a client");
    Arc::new(Journals::new(root, client, Uuid::nil()))
}
