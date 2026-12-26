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

/// What decides it: the flag, the configuration key, and the sign-in.
pub(crate) fn record_choice(
    local_flag: bool,
    configured: bool,
    login: Option<&sven_remote::RemoteLogin>,
) -> RecordChoice {
    match login {
        None => RecordChoice::Local("not signed in"),
        Some(_) if local_flag => RecordChoice::Local("--local"),
        Some(_) if !configured => RecordChoice::Local("tui.record is off"),
        Some(login) => RecordChoice::Recorded {
            server: login.server.clone(),
        },
    }
}

/// The recordings of the sessions this process opens, one per session: a
/// terminal's, or a headless run's (`--share`).
pub(crate) struct SessionRecordings {
    login: sven_remote::RemoteLogin,
    /// `terminal` or `headless`.
    origin: &'static str,
    directory: PathBuf,
    journal_root: PathBuf,
    recordings: Arc<Mutex<HashMap<Uuid, Option<Recording>>>>,
    started: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

impl SessionRecordings {
    pub(crate) fn new(
        login: sven_remote::RemoteLogin,
        origin: &'static str,
        directory: PathBuf,
        journal_root: PathBuf,
    ) -> Self {
        Self {
            login,
            origin,
            directory,
            journal_root,
            recordings: Arc::default(),
            started: Arc::default(),
        }
    }

    /// The observer that starts a recording for each session this process
    /// opens, once: a session opened again (after a model change) keeps the
    /// one it has.
    pub(crate) fn observer(&self) -> sven_frontend::agent::JournalObserver {
        let origin = self.origin;
        let (login, directory, root) = (
            self.login.clone(),
            self.directory.clone(),
            self.journal_root.clone(),
        );
        let (recordings, started) = (Arc::clone(&self.recordings), Arc::clone(&self.started));
        sven_frontend::agent::JournalObserver(Arc::new(move |conversation, journal| {
            let Ok(session) = Uuid::parse_str(conversation) else {
                return;
            };
            {
                let mut held = recordings.lock().unwrap_or_else(PoisonError::into_inner);
                if held.contains_key(&session) {
                    return;
                }
                held.insert(session, None);
            }
            let (login, directory, root, recordings, journal) = (
                login.clone(),
                directory.clone(),
                root.clone(),
                Arc::clone(&recordings),
                journal.clone(),
            );
            let task = tokio::spawn(async move {
                let start = RecordingStart {
                    control_url: &login.control_url,
                    token: &login.token,
                    session,
                    directory: &directory,
                    journal_root: &root,
                    journal,
                    run: sven_frontend::journal::host_run(),
                    origin,
                    title: None,
                };
                match Recording::start(start).await {
                    Ok(recording) => {
                        recordings
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .insert(session, Some(recording));
                    }
                    Err(e) => {
                        tracing::warn!("session {session} is kept on this machine only: {e:#}")
                    }
                }
            });
            started
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(task);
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
        assert_eq!(
            record_choice(false, true, Some(&login)),
            RecordChoice::Recorded {
                server: "https://server.example".into()
            }
        );
        assert_eq!(
            record_choice(true, true, Some(&login)),
            RecordChoice::Local("--local")
        );
        assert_eq!(
            record_choice(false, false, Some(&login)),
            RecordChoice::Local("tui.record is off")
        );
        assert_eq!(
            record_choice(false, true, None),
            RecordChoice::Local("not signed in")
        );
    }
}
