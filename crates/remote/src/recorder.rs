// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping an auditable record of
// agent work done in a terminal for its clients. If your team needs
// expertise in agent records and audit then you can procure our services by
// sending an email to info@swedishembedded.com.
//! A terminal session recorded on the server it is signed in to: the
//! session's conversation is kept there, from its journal, so its person can
//! audit and follow it from every surface.
//!
//! The terminal attaches an environment of its own for the session (keyed by
//! the computer, the directory and the session), starts the session's
//! conversation there under the session's id, and from then on the uploader
//! of `sven rc` ([`crate::host::journals`]) keeps the server's copy of the
//! journal in step: woken by each append, and once more as the terminal
//! stops. The journal stays on this machine whatever the server does; a
//! server that cannot be reached is caught up with later. The model calls
//! still go wherever the person chose; only the record goes to the server.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sven_control::remote::NewConversation;
use sven_journal::Journal;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::client::{EnvironmentTaken, RemoteClient};
use crate::host::journals::Journals;

/// How long one upload keeps trying before it leaves the rest for the next
/// wake.
const UPLOAD_WITHIN: Duration = Duration::from_secs(30);
/// How long the terminal's last upload may take as it stops.
const LAST_UPLOAD_WITHIN: Duration = Duration::from_secs(10);

/// What a recording starts from.
pub struct RecordingStart<'a> {
    /// The control URL and token of the server signed in to.
    pub control_url: &'a str,
    pub token: &'a str,
    /// The session, which is also its conversation's id on the server.
    pub session: Uuid,
    /// The directory the session works in, canonical.
    pub directory: &'a Path,
    /// Where the session's journal is kept, and the journal itself as this
    /// process holds it open.
    pub journal_root: &'a Path,
    pub journal: Journal,
    /// The run the journal is written as (its writer's id): the
    /// environment's run, which fences every upload.
    pub run: Uuid,
    /// Where the person started it: `terminal`, `headless` or `editor`;
    /// `imported` for a local session shared after it started, which the
    /// server keeps hidden until [`Recording::finish_import`] says the whole
    /// journal is stored.
    pub origin: &'a str,
    pub title: Option<String>,
    /// The person's labels for the conversation (`--label`, `tui.labels`).
    pub labels: Vec<String>,
}

/// A session being recorded. [`Recording::finish`] uploads what is left and
/// lets the environment go.
pub struct Recording {
    client: RemoteClient,
    journals: Arc<Journals>,
    session: Uuid,
    stop: Arc<Notify>,
    task: JoinHandle<()>,
}

impl Recording {
    /// Attaches the session's environment, starts its conversation (or
    /// finds the one this session already started) and begins uploading.
    ///
    /// # Errors
    ///
    /// The server refused the token, another live run holds the session, the
    /// server would not start the conversation, or it could not be reached.
    pub async fn start(start: RecordingStart<'_>) -> anyhow::Result<Self> {
        let mut client = RemoteClient::new(start.control_url, start.token)?;
        client
            .attach_terminal(&start.directory.to_string_lossy(), start.run, start.session)
            .await?;
        client
            .create_conversation(&NewConversation {
                id: Some(start.session),
                title: start.title,
                model: None,
                origin: Some(start.origin.to_string()),
                labels: start.labels,
            })
            .await?;
        let journals = Arc::new(Journals::new(
            start.journal_root.to_path_buf(),
            client.clone(),
            start.run,
        ));
        journals
            .open_with(start.session, start.journal.clone())
            .await;
        let wake = Arc::new(Notify::new());
        {
            let wake = Arc::clone(&wake);
            start.journal.on_appended(move || wake.notify_one());
        }
        let stop = Arc::new(Notify::new());
        let task = tokio::spawn(upload(
            Arc::clone(&journals),
            start.session,
            wake,
            Arc::clone(&stop),
        ));
        Ok(Self {
            client,
            journals,
            session: start.session,
            stop,
            task,
        })
    }

    /// For a session shared after it started: uploads the whole journal,
    /// then tells the server the import is complete, so the conversation
    /// shows; and lets the environment go.
    ///
    /// # Errors
    ///
    /// Entries are still not stored (the server could not be reached, or
    /// refused the run): nothing shows, and sharing again continues where
    /// this upload stopped.
    pub async fn finish_import(self) -> anyhow::Result<()> {
        self.stop.notify_one();
        let _ = self.task.await;
        let uploaded = self
            .journals
            .sync_all([self.session], LAST_UPLOAD_WITHIN)
            .await;
        let complete = uploaded.is_ok() && !self.journals.pending().contains(&self.session);
        let result = match (complete, uploaded) {
            (true, _) => self.client.mark_imported(self.session).await,
            (false, Err(e)) => Err(e),
            (false, Ok(())) => Err(anyhow::anyhow!(
                "not every entry of the session reached the server; share it again to continue"
            )),
        };
        if let Err(e) = self.client.detach_environment().await {
            tracing::info!(
                "sharing {}: the environment was not let go: {e:#}",
                self.session
            );
        }
        result
    }

    /// Uploads what the server lacks, and lets the environment go so the
    /// session attaches at once when it is resumed.
    pub async fn finish(self) {
        self.stop.notify_one();
        let _ = self.task.await;
        if let Err(e) = self
            .journals
            .sync_all([self.session], LAST_UPLOAD_WITHIN)
            .await
        {
            tracing::warn!(
                "recording {}: the last upload did not finish: {e:#}",
                self.session
            );
        }
        if let Err(e) = self.client.detach_environment().await {
            tracing::info!(
                "recording {}: the environment was not let go: {e:#}",
                self.session
            );
        }
    }
}

/// Uploads at each append until told to stop, or until another run holds
/// the session.
async fn upload(journals: Arc<Journals>, session: Uuid, wake: Arc<Notify>, stop: Arc<Notify>) {
    loop {
        tokio::select! {
            () = wake.notified() => {}
            () = stop.notified() => return,
        }
        if let Err(e) = journals.sync_all([session], UPLOAD_WITHIN).await {
            if e.downcast_ref::<EnvironmentTaken>().is_some() {
                tracing::warn!(
                    "recording {session}: another run holds this session now; recording here stops"
                );
                return;
            }
            tracing::warn!("recording {session}: {e:#}");
        }
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
