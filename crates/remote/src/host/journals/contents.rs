// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for complete agent records, however
// long the work they hold, for its clients. If your team needs expertise in
// resumable replication of large records then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What the entries of a journal name by digest (long texts, images, a
//! run's records), sent to the server whole.
//!
//! They go after the entries that name them, by a loop of their own
//! ([`send_loop`]): a turn's end never waits for a large payload. The file
//! [`SENT`] beside a journal names the highest entry whose payloads the
//! server has, so what it lacks (it was away, it refused, or the entries are
//! from a release that sent no payloads) is found again after a restart. One
//! the server will not take stays on the machine and is offered again in the
//! next run. A payload is read from its file a part at a time and never cut.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sven_control::remote::PAYLOAD_LIMIT;
use sven_journal::{JournalReader, RawEntry};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use uuid::Uuid;

use super::{Journals, SharedJournals, UPLOADED};
use crate::client::{EnvironmentTaken, JournalUnavailable, PayloadNotTaken};

/// The file beside a journal naming the highest entry whose payloads the
/// server has.
const SENT: &str = "contents_uploaded";

impl Journals {
    /// Has [`send_loop`] send what the entries of `id` name.
    pub(super) fn contents_due(&self, id: Uuid) {
        self.state().contents.insert(id);
        self.contents_wake.notify_one();
    }

    /// Every conversation kept here whose payloads the server may lack.
    fn unsent_contents(&self) -> Vec<Uuid> {
        let Ok(kept) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        kept.flatten()
            .filter_map(|dir| dir.file_name().to_str()?.parse().ok())
            .filter(|id| self.noted(*id, SENT) < self.noted(*id, UPLOADED))
            .collect()
    }

    /// Sends the server each payload it lacks of the entries of `id` it has.
    /// One it will not take is left here for the run and the rest go on.
    ///
    /// # Errors
    ///
    /// The server could not be reached or cannot take one now (call again), or
    /// refused the run ([`EnvironmentTaken`]).
    pub(in crate::host) async fn send_contents(&self, id: Uuid) -> anyhow::Result<()> {
        let through = self.noted(id, UPLOADED);
        let sent = {
            let state = self.state();
            if state.off {
                return Ok(());
            }
            let this_run = state.contents_through.get(&id).copied().unwrap_or(0);
            self.noted(id, SENT).max(this_run)
        };
        if sent >= through {
            return Ok(());
        }
        let reader = JournalReader::new(&self.root, &id.to_string());
        let entries = {
            let reader = reader.clone();
            tokio::task::spawn_blocking(move || reader.entries()).await??
        };
        let mut refused = false;
        for entry in entries.iter().filter(|e| e.seq > sent && e.seq <= through) {
            for digest in entry.body.payloads() {
                let Some(path) = reader.payload_path(digest) else {
                    continue;
                };
                match self.send_payload(id, digest, &path).await {
                    Ok(()) => {}
                    Err(e) if e.downcast_ref::<JournalUnavailable>().is_some() => {
                        self.turn_off(&format!("{e:#}"));
                        return Ok(());
                    }
                    Err(e) if e.downcast_ref::<PayloadNotTaken>().is_some() => {
                        tracing::warn!("conversation {id}: {digest} is kept here only: {e}");
                        refused = true;
                    }
                    Err(e) => return Err(e),
                }
            }
            self.state().contents_through.insert(id, entry.seq);
            if !refused {
                self.note(id, SENT, entry.seq);
            }
        }
        Ok(())
    }

    /// Sends the server, before the entries `entries` that name them, the
    /// payloads that fit one request, so the server can read every entry it
    /// stores. A larger one, or one the server will not take, is left to
    /// [`send_loop`]: a turn's end does not wait for it.
    ///
    /// # Errors
    ///
    /// The server could not be reached, or refused the run
    /// ([`EnvironmentTaken`]): the entries wait.
    pub(super) async fn send_contents_before(
        &self,
        id: Uuid,
        entries: &[RawEntry],
    ) -> anyhow::Result<()> {
        let Some(last) = entries.last().map(|e| e.seq) else {
            return Ok(());
        };
        let reader = JournalReader::new(&self.root, &id.to_string());
        let mut all_sent = true;
        for digest in stored_digests(entries) {
            let Some(path) = reader.payload_path(&digest) else {
                tracing::warn!("conversation {id}: payload {digest} is no longer kept here; its entry goes without it");
                continue;
            };
            let fits = tokio::fs::metadata(&path)
                .await
                .is_ok_and(|m| m.len() <= PAYLOAD_LIMIT as u64);
            if !fits {
                all_sent = false;
                continue;
            }
            match self.send_payload(id, &digest, &path).await {
                Ok(()) => {}
                Err(e) if e.downcast_ref::<PayloadNotTaken>().is_some() => {
                    tracing::warn!(
                        "conversation {id}: the server did not store payload {digest}: {e:#}"
                    );
                    all_sent = false;
                }
                Err(e) => return Err(e),
            }
        }
        // Only when everything the server confirmed before has its payloads
        // too, is the mark moved past this batch.
        if all_sent && self.noted(id, SENT) == self.noted(id, UPLOADED) {
            self.note(id, SENT, last);
        }
        Ok(())
    }

    /// Sends the payload `digest` of `id` now. When that fails it is sent
    /// with the entry that names it.
    pub(in crate::host) async fn send_kept(&self, id: Uuid, digest: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.state().off,
            "the server keeps no journal from this host"
        );
        let reader = JournalReader::new(&self.root, &id.to_string());
        match reader.payload_path(digest) {
            Some(path) => self.send_payload(id, digest, &path).await,
            None => Ok(()),
        }
    }

    /// Sends the payload `digest` kept at `path`, in as many requests as it
    /// needs. One that is not here (the server's own, or removed since) is not
    /// sent.
    async fn send_payload(&self, id: Uuid, digest: &str, path: &Path) -> anyhow::Result<()> {
        let mut file = match tokio::fs::File::open(path).await {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let total = file.metadata().await?.len();
        if total <= PAYLOAD_LIMIT as u64 {
            let bytes = read_part(&mut file).await?;
            return self.client.put_journal_payload(id, digest, bytes).await;
        }
        let mut offset = 0;
        // The server may ask for bytes again (it lost what had arrived), but
        // not for ever.
        for _ in 0..2 * total.div_ceil(PAYLOAD_LIMIT as u64) {
            file.seek(std::io::SeekFrom::Start(offset)).await?;
            let bytes = read_part(&mut file).await?;
            offset = self
                .client
                .put_journal_payload_part(id, digest, offset, total, bytes)
                .await?;
            if offset == total {
                return Ok(());
            }
            anyhow::ensure!(
                offset < total,
                "the server says it holds {offset} of the {total} bytes of {digest}"
            );
        }
        anyhow::bail!("the server did not put {digest} together")
    }

    fn sent_file(&self, id: Uuid, name: &str) -> PathBuf {
        self.root.join(id.to_string()).join(name)
    }

    /// The number noted in the file `name` beside `id`'s journal, or 0.
    pub(super) fn noted(&self, id: Uuid, name: &str) -> u64 {
        std::fs::read_to_string(self.sent_file(id, name))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .unwrap_or(0)
    }

    /// Notes `seq` in the file `name` beside `id`'s journal, if it is past
    /// what is noted.
    pub(super) fn note(&self, id: Uuid, name: &str, seq: u64) {
        if seq <= self.noted(id, name) {
            return;
        }
        if let Err(e) = sven_roots::write_atomic(
            &self.sent_file(id, name),
            seq.to_string().as_bytes(),
            sven_roots::Durability::Durable,
        ) {
            tracing::warn!("conversation {id}: what the server holds is not noted: {e}");
        }
    }
}

/// At most [`PAYLOAD_LIMIT`] bytes of `file` from where it is.
async fn read_part(file: &mut tokio::fs::File) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(PAYLOAD_LIMIT as u64)
        .read_to_end(&mut bytes)
        .await?;
    Ok(bytes)
}

/// Sends payloads as they are due, and first those an earlier run left,
/// until the run is replaced. What fails is tried again with backoff.
pub(in crate::host) async fn send_loop(journals: SharedJournals) {
    let left = {
        let journals = SharedJournals::clone(&journals);
        tokio::task::spawn_blocking(move || journals.unsent_contents()).await
    };
    journals.state().contents.extend(left.unwrap_or_default());
    let mut backoff = Duration::from_millis(500);
    loop {
        let due: Vec<Uuid> = journals.state().contents.drain().collect();
        if due.is_empty() {
            journals.contents_wake.notified().await;
            continue;
        }
        let mut failed = false;
        for id in due {
            if let Err(e) = journals.send_contents(id).await {
                if e.downcast_ref::<EnvironmentTaken>().is_some() {
                    return;
                }
                tracing::warn!("conversation {id}: its contents are sent later: {e:#}");
                journals.state().contents.insert(id);
                failed = true;
            }
        }
        if failed {
            tokio::time::sleep(backoff).await;
            backoff = (backoff * 2).min(super::super::MAX_BACKOFF);
        } else {
            backoff = Duration::from_millis(500);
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
