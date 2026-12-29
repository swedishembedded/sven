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
//! of `sven rc` (`host::journals`) keeps the server's copy of the
//! journal in step: woken by each append, and once more as the terminal
//! stops. The server's own facts for the session (`journal_append`: a
//! decision or a message recorded elsewhere) are taken from the command
//! stream and appended to the journal as they were written. The journal
//! stays on this machine whatever the server does; a
//! server that cannot be reached is caught up with later. The model calls
//! still go wherever the person chose; only the record goes to the server.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt as _;
use sven_control::remote::{EventBatch, NewConversation};
use sven_control::ControlCommand;
use sven_journal::{Journal, WriterKind};
use tokio::sync::{mpsc, watch, Notify};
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
    /// Where what a person does on another surface goes, for the terminal
    /// to carry out (SL-SPEC-004 TUI-28): their messages to the session and
    /// their decisions on its waiting calls and questions. None takes none.
    pub elsewhere: Option<mpsc::UnboundedSender<Elsewhere>>,
}

/// What a person did for a recorded session on another surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Elsewhere {
    /// A message to the session: the terminal shows it as its writer's
    /// (`author`, none for the owner) and its agent answers it.
    Message {
        session: Uuid,
        text: String,
        author: Option<String>,
    },
    /// A decision on the call that waits for permission (the session's own
    /// approval id, as its journal names it).
    Decision {
        session: Uuid,
        call_id: String,
        approved: bool,
    },
    /// An answer to a question the session's agent asked.
    Answer {
        session: Uuid,
        id: String,
        answer: String,
    },
}

/// A session being recorded. [`Recording::finish`] uploads what is left and
/// lets the environment go.
pub struct Recording {
    client: RemoteClient,
    journals: Arc<Journals>,
    session: Uuid,
    stop: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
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
        let (stop, stopped) = watch::channel(false);
        let tasks = vec![
            tokio::spawn(upload(
                Arc::clone(&journals),
                start.session,
                Arc::clone(&wake),
                stopped.clone(),
            )),
            tokio::spawn(take_facts(
                client.clone(),
                start.journal.clone(),
                start.session,
                start.run,
                wake,
                stopped,
                start.elsewhere,
            )),
        ];
        Ok(Self {
            client,
            journals,
            session: start.session,
            stop,
            tasks,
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
    pub async fn finish_import(mut self) -> anyhow::Result<()> {
        self.stopped().await;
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
    pub async fn finish(mut self) {
        self.stopped().await;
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

impl Recording {
    /// Stops its tasks and waits for them.
    async fn stopped(&mut self) {
        let _ = self.stop.send(true);
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
    }
}

/// Resolves once the recording is told to stop.
async fn until_stopped(stopped: &mut watch::Receiver<bool>) {
    let _ = stopped.wait_for(|stop| *stop).await;
}

/// Uploads at each append until told to stop, or until another run holds
/// the session.
async fn upload(
    journals: Arc<Journals>,
    session: Uuid,
    wake: Arc<Notify>,
    mut stopped: watch::Receiver<bool>,
) {
    loop {
        tokio::select! {
            () = wake.notified() => {}
            () = until_stopped(&mut stopped) => return,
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

/// How long the command stream waits before it is opened again after it
/// broke, at most.
const MAX_REOPEN: Duration = Duration::from_secs(30);

/// The wait before the command stream is opened again after it ended, and the
/// first one after it could not be opened.
const FIRST_REOPEN: Duration = Duration::from_millis(500);

/// Takes the server's facts for the session from the environment's command
/// stream, appends them to the journal as written, and says how far it took
/// the stream. A person's message, decision or answer from another surface
/// goes to `elsewhere`, for the terminal to carry out (TUI-28). It takes
/// nothing else: a command of another kind is not for it, and it stops
/// acknowledging there, leaving that command (and what follows) to the
/// server, which keeps it pending.
async fn take_facts(
    client: RemoteClient,
    journal: Journal,
    session: Uuid,
    run: Uuid,
    wake: Arc<Notify>,
    mut stopped: watch::Receiver<bool>,
    elsewhere: Option<mpsc::UnboundedSender<Elsewhere>>,
) {
    let mut taken = 0;
    let mut reopen = FIRST_REOPEN;
    loop {
        let opened = tokio::select! {
            opened = client.commands(taken) => opened,
            () = until_stopped(&mut stopped) => return,
        };
        let mut commands = match opened {
            Ok(commands) => Box::pin(commands),
            Err(e) => {
                if e.downcast_ref::<EnvironmentTaken>().is_some() {
                    return;
                }
                tracing::info!("recording {session}: the command stream: {e:#}");
                tokio::select! {
                    () = tokio::time::sleep(reopen) => {}
                    () = until_stopped(&mut stopped) => return,
                }
                reopen = (reopen * 2).min(MAX_REOPEN);
                continue;
            }
        };
        reopen = FIRST_REOPEN;
        loop {
            let next = tokio::select! {
                next = commands.next() => next,
                () = until_stopped(&mut stopped) => return,
            };
            let Some(Ok(envelope)) = next else { break };
            match envelope.command {
                ControlCommand::JournalAppend {
                    session_id,
                    entries,
                } if session_id == session => {
                    let facts: Vec<_> = entries
                        .into_iter()
                        .filter(|fact| fact.writer.kind == WriterKind::Server)
                        .collect();
                    let journal = journal.clone();
                    match tokio::task::spawn_blocking(move || journal.append_facts(facts)).await {
                        Ok(Ok(_)) => wake.notify_one(),
                        _ => {
                            tracing::warn!("recording {session}: a fact of the server could not be appended; it is taken again");
                            break;
                        }
                    }
                }
                command => match (&elsewhere, from_elsewhere(&command, session)) {
                    // The terminal gone: nobody carries it out; it is still taken.
                    (Some(to), Some(done)) => {
                        let _ = to.send(done);
                    }
                    _ => {
                        tracing::info!("recording {session}: a command this terminal does not take waits on the server: {command:?}");
                        // Nothing after it is acknowledged until another surface takes it.
                        until_stopped(&mut stopped).await;
                        return;
                    }
                },
            }
            taken = envelope.seq;
            let batch = EventBatch {
                run,
                events: Vec::new(),
                acked_through: Some(taken),
                working: Vec::new(),
                status: None,
            };
            if let Err(e) = client.post_events(&batch).await {
                tracing::info!("recording {session}: the server was not told how far the stream was taken: {e:#}");
            }
        }
        // The stream ended: opened again after a wait, as the host's own is. A
        // server or proxy that ends every stream at once would otherwise be
        // asked hundreds of times a second.
        tokio::select! {
            () = tokio::time::sleep(FIRST_REOPEN) => {}
            () = until_stopped(&mut stopped) => return,
        }
    }
}

/// What `command` asks of the recorded `session` from another surface, if
/// it is a person's message, decision or answer for it.
fn from_elsewhere(command: &ControlCommand, session: Uuid) -> Option<Elsewhere> {
    match command {
        ControlCommand::SendInput {
            session_id,
            text,
            author,
            ..
        } if *session_id == session => Some(Elsewhere::Message {
            session,
            text: text.clone(),
            author: author.clone(),
        }),
        ControlCommand::ApproveTool {
            session_id,
            call_id,
        } if *session_id == session => Some(Elsewhere::Decision {
            session,
            call_id: call_id.clone(),
            approved: true,
        }),
        ControlCommand::DenyTool {
            session_id,
            call_id,
            ..
        } if *session_id == session => Some(Elsewhere::Decision {
            session,
            call_id: call_id.clone(),
            approved: false,
        }),
        ControlCommand::AnswerQuestion {
            session_id,
            id,
            answer,
        } if *session_id == session => Some(Elsewhere::Answer {
            session,
            id: id.clone(),
            answer: answer.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
#[path = "recorder_tests.rs"]
mod tests;
