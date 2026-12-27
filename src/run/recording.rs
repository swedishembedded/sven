// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping an auditable record of
// agent work done in a terminal for its clients. If your team needs
// expertise in agent records and audit then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Whether this terminal records its sessions on the server it is signed in
//! to, and the recordings while it runs (SL-SPEC-004 D-10): an interactive
//! terminal of a signed-in person records each session it opens, unless
//! `--local` or `tui.record: false` says not to. Without a sign-in nothing is
//! recorded and nothing is asked.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use sven_remote::recorder::{Recording, RecordingStart};
use uuid::Uuid;

/// Why this run records or does not: what the status line says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecordChoice {
    /// Each session is recorded on this server.
    Recorded { server: String },
    /// Sessions stay on this machine, and why.
    Local(&'static str),
}

/// What decides it: the flag, the configuration key, the sign-in, and
/// whether the account requires recording (D-13): then every interactive
/// session is recorded, whatever the configuration says, and `--local` is
/// refused.
///
/// # Errors
///
/// `--local` where the account requires recording.
pub(crate) fn record_choice(
    local_flag: bool,
    configured: bool,
    login: Option<&sven_remote::RemoteLogin>,
    required: bool,
) -> anyhow::Result<RecordChoice> {
    Ok(match login {
        None => RecordChoice::Local("not signed in"),
        Some(login) if required => {
            anyhow::ensure!(
                !local_flag,
                "{} requires its members' terminal sessions to be recorded, so --local is refused",
                login.account
            );
            RecordChoice::Recorded {
                server: login.server.clone(),
            }
        }
        Some(_) if local_flag => RecordChoice::Local("--local"),
        Some(_) if !configured => RecordChoice::Local("tui.record is off"),
        Some(login) => RecordChoice::Recorded {
            server: login.server.clone(),
        },
    })
}

/// Whether the account signed in to requires recording, as the server says
/// now; a server that cannot be asked is taken to require nothing (the
/// recording itself then says why it could not start).
pub(crate) async fn recording_required(login: &sven_remote::RemoteLogin) -> bool {
    let Ok(client) = sven_remote::RemoteClient::new(&login.control_url, &login.token) else {
        return false;
    };
    match tokio::time::timeout(std::time::Duration::from_secs(5), client.whoami()).await {
        Ok(Ok(whoami)) => whoami.recording_required(),
        Ok(Err(e)) => {
            tracing::info!("could not ask the server whether recording is required: {e:#}");
            false
        }
        Err(_) => false,
    }
}

/// The recordings of the sessions this process opens, one per session: a
/// terminal's, or a headless run's (`--share`). Armed, each session is
/// recorded as it opens; otherwise each is kept ready, and `/share` records
/// it from its first entry (SL-SPEC-004 TUI-33).
pub(crate) struct SessionRecordings {
    login: sven_remote::RemoteLogin,
    /// `terminal` or `headless`.
    origin: &'static str,
    /// The labels each recorded conversation is given.
    labels: Vec<String>,
    directory: PathBuf,
    journal_root: PathBuf,
    /// Whether each session is recorded as it opens.
    armed: bool,
    /// The sessions recorded, or starting (`None`).
    recordings: Arc<Mutex<HashMap<Uuid, Option<Recording>>>>,
    /// The journals of the sessions not recorded, for `/share`.
    ready: Arc<Mutex<HashMap<Uuid, sven_journal::Journal>>>,
    started: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

/// What a recording needs besides its session and journal.
#[derive(Clone)]
struct Recorder {
    login: sven_remote::RemoteLogin,
    origin: &'static str,
    labels: Vec<String>,
    directory: PathBuf,
    journal_root: PathBuf,
    recordings: Arc<Mutex<HashMap<Uuid, Option<Recording>>>>,
}

impl Recorder {
    /// Records `session` from its first entry and keeps the recording; a
    /// failure leaves it on this machine, and says why.
    async fn record(&self, session: Uuid, journal: sven_journal::Journal) -> Result<(), String> {
        let start = RecordingStart {
            control_url: &self.login.control_url,
            token: &self.login.token,
            session,
            directory: &self.directory,
            journal_root: &self.journal_root,
            journal,
            run: sven_frontend::journal::host_run(),
            origin: self.origin,
            title: None,
            labels: self.labels.clone(),
        };
        match Recording::start(start).await {
            Ok(recording) => {
                self.recordings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(session, Some(recording));
                Ok(())
            }
            Err(e) => {
                self.recordings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&session);
                Err(format!("{e:#}"))
            }
        }
    }
}

impl SessionRecordings {
    pub(crate) fn new(
        login: sven_remote::RemoteLogin,
        origin: &'static str,
        labels: Vec<String>,
        directory: PathBuf,
        journal_root: PathBuf,
        armed: bool,
    ) -> Self {
        Self {
            login,
            origin,
            labels,
            directory,
            journal_root,
            armed,
            recordings: Arc::default(),
            ready: Arc::default(),
            started: Arc::default(),
        }
    }

    fn recorder(&self) -> Recorder {
        Recorder {
            login: self.login.clone(),
            origin: self.origin,
            labels: self.labels.clone(),
            directory: self.directory.clone(),
            journal_root: self.journal_root.clone(),
            recordings: Arc::clone(&self.recordings),
        }
    }

    /// The observer told of each session this process opens: armed, it
    /// starts the session's recording, once (a session opened again after a
    /// model change keeps the one it has); otherwise it keeps the session's
    /// journal for `/share`.
    pub(crate) fn observer(&self) -> sven_frontend::agent::JournalObserver {
        let recorder = self.recorder();
        let (armed, ready, started) = (
            self.armed,
            Arc::clone(&self.ready),
            Arc::clone(&self.started),
        );
        sven_frontend::agent::JournalObserver(Arc::new(move |conversation, journal| {
            let Ok(session) = Uuid::parse_str(conversation) else {
                return;
            };
            if !armed {
                ready
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .entry(session)
                    .or_insert_with(|| journal.clone());
                return;
            }
            {
                let mut held = recorder
                    .recordings
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if held.contains_key(&session) {
                    return;
                }
                held.insert(session, None);
            }
            let (recorder, journal) = (recorder.clone(), journal.clone());
            let task = tokio::spawn(async move {
                if let Err(e) = recorder.record(session, journal).await {
                    tracing::warn!("session {session} is kept on this machine only: {e}");
                }
            });
            started
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(task);
        }))
    }

    /// What `/share` calls: records the session from its first entry, and
    /// says so; a session recorded already is said to be.
    pub(crate) fn sharer(&self) -> sven_frontend::agent::JournalSharer {
        let recorder = self.recorder();
        let ready = Arc::clone(&self.ready);
        let server = self.login.server.clone();
        sven_frontend::agent::JournalSharer(Arc::new(move |conversation| {
            let (recorder, ready, server) = (recorder.clone(), Arc::clone(&ready), server.clone());
            Box::pin(async move {
                let session = Uuid::parse_str(&conversation).map_err(|_| {
                    format!("{conversation} does not name a session sven can share")
                })?;
                {
                    let mut held = recorder
                        .recordings
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if held.contains_key(&session) {
                        return Ok(format!("this session is recorded on {server} already"));
                    }
                    held.insert(session, None);
                }
                let journal = ready
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&session);
                let Some(journal) = journal else {
                    recorder
                        .recordings
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(&session);
                    return Err("this session keeps no journal to share".into());
                };
                match recorder.record(session, journal.clone()).await {
                    Ok(()) => Ok(format!(
                        "shared with {server}; it is recorded there from now on"
                    )),
                    Err(e) => {
                        ready
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(session, journal);
                        Err(e)
                    }
                }
            })
        }))
    }

    /// Waits for recordings still starting, then uploads what each lacks and
    /// lets its environment go.
    pub(crate) async fn finish(self) {
        let starting =
            std::mem::take(&mut *self.started.lock().unwrap_or_else(PoisonError::into_inner));
        for task in starting {
            let _ = task.await;
        }
        let recordings: Vec<Recording> = self
            .recordings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain()
            .filter_map(|(_, r)| r)
            .collect();
        for recording in recordings {
            recording.finish().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> sven_remote::RemoteLogin {
        sven_remote::login::parse(
            r#"{"server":"https://server.example","control_url":"https://server.example/api","openai_base_url":"https://server.example/v1","token":"k","workspace_id":"6f1b7a52-0a56-4a7e-9a39-7c1c7a2f9d10","workspace_name":"box","account":"Acme AB"}"#,
            "test",
        )
        .unwrap()
    }

    /// D-10: a signed-in interactive terminal records unless the flag or
    /// the configuration says not to; without a sign-in nothing is recorded.
    #[test]
    fn a_signed_in_terminal_records_unless_told_not_to() {
        let login = login();
        let recorded = RecordChoice::Recorded {
            server: "https://server.example".into(),
        };
        assert_eq!(
            record_choice(false, true, Some(&login), false).unwrap(),
            recorded
        );
        assert_eq!(
            record_choice(true, true, Some(&login), false).unwrap(),
            RecordChoice::Local("--local")
        );
        assert_eq!(
            record_choice(false, false, Some(&login), false).unwrap(),
            RecordChoice::Local("tui.record is off")
        );
        assert_eq!(
            record_choice(false, true, None, false).unwrap(),
            RecordChoice::Local("not signed in")
        );
    }

    /// D-13: where the account requires recording, every interactive session
    /// is recorded whatever the configuration says, and `--local` is
    /// refused before anything starts.
    #[test]
    fn an_account_that_requires_recording_records_every_session() {
        let login = login();
        let recorded = RecordChoice::Recorded {
            server: "https://server.example".into(),
        };
        assert_eq!(
            record_choice(false, false, Some(&login), true).unwrap(),
            recorded
        );
        let refused = record_choice(true, true, Some(&login), true).unwrap_err();
        assert!(
            refused.to_string().contains("--local is refused"),
            "{refused}"
        );
    }

    /// TUI-33: `/share` of a session kept on this machine says why it cannot
    /// when there is nothing to share, and that a recorded session is
    /// recorded already; nothing is uploaded twice.
    #[tokio::test]
    async fn share_says_what_it_did_and_never_records_twice() {
        let dir = tempfile::tempdir().unwrap();
        let recordings = SessionRecordings::new(
            login(),
            "terminal",
            Vec::new(),
            dir.path().into(),
            dir.path().into(),
            false,
        );
        let share = recordings.sharer();
        let not_a_session = (share.0)("not-a-uuid".into()).await.unwrap_err();
        assert!(
            not_a_session.contains("does not name a session"),
            "{not_a_session}"
        );
        let session = Uuid::new_v4();
        let none = (share.0)(session.to_string()).await.unwrap_err();
        assert!(none.contains("keeps no journal"), "{none}");
        recordings.recordings.lock().unwrap().insert(session, None);
        let again = (share.0)(session.to_string()).await.unwrap();
        assert_eq!(
            again,
            "this session is recorded on https://server.example already"
        );
    }
}
