// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting every tool an
// engineer works in drive the same running agent, for its clients. If your
// team needs expertise in agent hosting and supervision then you can procure
// our services by sending an email to info@swedishembedded.com.
//! A running host's link to the fronts on this machine that supervise it:
//! an editor, a terminal, a script. A front sees every command the host takes
//! (from the server or from any front) and every event its sessions send,
//! in the order the host handles them, and sends commands that the host
//! handles exactly as the server's.
//!
//! The link adds nothing a session can tell apart: commands from a front go
//! through the same router and the sessions' events still go to the server.
//! The server stays where conversations live; a front that starts a turn
//! posts the message to the server, which orders it with everything else.

use std::path::PathBuf;
use std::sync::Arc;

pub mod loop_control;

use sven_control::{ControlCommand, ControlEvent};
use tokio::sync::{broadcast, mpsc, Notify};
use uuid::Uuid;

pub use super::environment::EnvironmentTools;
use super::upload::Upload;
use crate::client::RemoteClient;

/// How many observations a front may fall behind by before it misses some
/// and is told so ([`broadcast::error::RecvError::Lagged`]); it then reads
/// the conversation's state from the server again.
const OBSERVED: usize = 4096;

/// Something the host handled, as a front sees it.
#[derive(Debug, Clone)]
pub enum Observed {
    /// A command the host took, from the server or a front.
    Command(ControlCommand),
    /// An event one of its sessions sent.
    Event(ControlEvent),
    /// A conversation's journal has entries written since its last such
    /// news (a turn ended, a loop step moved, a command's outcome): a
    /// front that follows it reads what came after what it has.
    Journal { session_id: Uuid },
}

/// Who the host is and where it works, once attached.
#[derive(Debug, Clone)]
pub struct HostIdentity {
    pub server: String,
    pub workspace_name: String,
    pub account: String,
    pub environment_id: Uuid,
    pub run: Uuid,
    pub working_dir: PathBuf,
}

/// A front's handle on a running host. Cheap to clone; every clone is the
/// same host.
#[derive(Clone)]
pub struct HostLink {
    identity: HostIdentity,
    environment: Arc<super::environment::Environment>,
    /// The server's OpenAI-compatible endpoint and this host's key for it.
    models: (String, String),
    commands: mpsc::Sender<ControlCommand>,
    observed: broadcast::Sender<Observed>,
    client: RemoteClient,
    stop: Arc<Notify>,
    /// Where the host keeps its conversations' journals.
    journal_root: PathBuf,
    /// The revision each conversation's loop holds.
    loop_revisions: Arc<super::loops::LoopRevisions>,
}

impl HostLink {
    #[must_use]
    pub fn identity(&self) -> &HostIdentity {
        &self.identity
    }

    /// Everything the host handles from now on.
    #[must_use]
    pub fn observe(&self) -> broadcast::Receiver<Observed> {
        self.observed.subscribe()
    }

    /// Has the host handle `command` as it would the server's.
    ///
    /// # Errors
    ///
    /// The host has stopped.
    pub async fn send(&self, command: ControlCommand) -> anyhow::Result<()> {
        self.commands
            .send(command)
            .await
            .map_err(|_| anyhow::anyhow!("the host has stopped"))
    }

    /// The host's own connection to its server, for what a front asks the
    /// server on the person's behalf (their conversations, a message they
    /// typed, a decision they made). The key stays in this process.
    #[must_use]
    pub fn server(&self) -> &RemoteClient {
        &self.client
    }

    /// The server's OpenAI-compatible endpoint and this host's key for it,
    /// for what a front does with the server's models on the person's
    /// behalf (dictation). The key stays in this process.
    #[must_use]
    pub fn model_endpoint(&self) -> (&str, &str) {
        (&self.models.0, &self.models.1)
    }

    /// Lends the host's sessions an environment's tools under `name` (its
    /// tools are `<name>-<tool>`), or withdraws them (`None`). Sessions that
    /// are idle open again with the change; one whose turn runs keeps what
    /// it had until it is idle.
    pub fn set_environment_tools(
        &self,
        name: &str,
        tools: Option<super::environment::EnvironmentTools>,
    ) {
        self.environment.set(name, tools);
    }

    /// Stops the host, as Ctrl-C would.
    pub fn stop(&self) {
        self.stop.notify_one();
    }
}

/// The host's side of the link: where its command loop and its sessions'
/// uploads pass through, so every front sees them.
pub(super) struct LinkTaps {
    pub(super) link: HostLink,
    /// Commands from the server's stream and from fronts, to the router.
    pub(super) inbound: mpsc::Sender<ControlCommand>,
    /// Uploads from the sessions, to the uploader.
    pub(super) uploads: mpsc::Sender<Upload>,
    pub(super) stop: Arc<Notify>,
    pub(super) environment: Arc<super::environment::Environment>,
    pub(super) loop_revisions: Arc<super::loops::LoopRevisions>,
}

/// Starts the uploader for the run `client` attached with, and the taps in
/// front of it and of the router; answers the taps and what the router
/// reads.
pub(super) fn wire(
    login: &crate::login::RemoteLogin,
    who: &sven_control::remote::WhoAmI,
    client: &RemoteClient,
    working_dir: &std::path::Path,
    telemetry: super::upload::Telemetry,
    journals: Option<super::journals::SharedJournals>,
    journal_root: PathBuf,
) -> (LinkTaps, mpsc::Receiver<ControlCommand>) {
    let (environment_id, run) = client.attached().unwrap_or_default();
    let identity = HostIdentity {
        server: login.server.clone(),
        workspace_name: who.workspace_name.clone(),
        account: who.account.clone(),
        environment_id,
        run,
        working_dir: working_dir.to_path_buf(),
    };
    let (to_uploader, upload_rx) = mpsc::channel(super::UPLOAD_QUEUE);
    if let Some(journals) = &journals {
        tokio::spawn(super::journals::send_loop(Arc::clone(journals)));
    }
    tokio::spawn(super::upload::upload_loop(
        client.clone(),
        upload_rx,
        run,
        telemetry,
        journals,
    ));
    let (routed, routed_rx) = mpsc::channel(super::SESSION_QUEUE);
    let models = (login.openai_base_url.clone(), login.token.clone());
    let taps = tap(
        identity,
        models,
        client.clone(),
        routed,
        to_uploader,
        super::SESSION_QUEUE,
        journal_root,
    );
    (taps, routed_rx)
}

impl LinkTaps {
    /// Gives the link to whoever asked for it in the host's options. One that
    /// went away before the host was ready changes nothing.
    pub(super) fn hand_to(&self, to: Option<tokio::sync::oneshot::Sender<HostLink>>) {
        if let Some(to) = to {
            let _ = to.send(self.link.clone());
        }
    }

    /// Ends when the host is to stop: Ctrl-C, or a front asked.
    pub(super) async fn stopped(&self) {
        tokio::select! {
            () = crate::stop::requested() => {}
            () = self.stop.notified() => {}
        }
    }
}

/// Puts the observation taps between the command loop and `routed`, and
/// between the sessions and `to_uploader`, and answers the link fronts use
/// with the channels the host's own tasks now send into.
pub(super) fn tap(
    identity: HostIdentity,
    models: (String, String),
    client: RemoteClient,
    routed: mpsc::Sender<ControlCommand>,
    to_uploader: mpsc::Sender<Upload>,
    queue: usize,
    journal_root: PathBuf,
) -> LinkTaps {
    let (observed, _) = broadcast::channel(OBSERVED);
    let (inbound, mut inbound_rx) = mpsc::channel::<ControlCommand>(queue);
    let seen = observed.clone();
    tokio::spawn(async move {
        while let Some(command) = inbound_rx.recv().await {
            // Nobody watching is no reason to stop.
            let _ = seen.send(Observed::Command(command.clone()));
            if routed.send(command).await.is_err() {
                break;
            }
        }
    });
    let (uploads, mut uploads_rx) = mpsc::channel::<Upload>(queue);
    let seen = observed.clone();
    tokio::spawn(async move {
        while let Some(upload) = uploads_rx.recv().await {
            match &upload {
                Upload::Event(event) => {
                    let _ = seen.send(Observed::Event(event.as_ref().clone()));
                }
                Upload::Journal(session_id) => {
                    let _ = seen.send(Observed::Journal {
                        session_id: *session_id,
                    });
                }
                _ => {}
            }
            if to_uploader.send(upload).await.is_err() {
                break;
            }
        }
    });
    let stop = Arc::new(Notify::new());
    let environment = Arc::new(super::environment::Environment::default());
    let loop_revisions = Arc::new(super::loops::LoopRevisions::default());
    LinkTaps {
        link: HostLink {
            identity,
            environment: Arc::clone(&environment),
            models,
            commands: inbound.clone(),
            observed,
            client,
            stop: Arc::clone(&stop),
            journal_root,
            loop_revisions: Arc::clone(&loop_revisions),
        },
        inbound,
        uploads,
        stop,
        environment,
        loop_revisions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::SessionEvent;

    fn identity() -> HostIdentity {
        HostIdentity {
            server: "http://localhost".into(),
            workspace_name: "box".into(),
            account: "Acme".into(),
            environment_id: Uuid::new_v4(),
            run: Uuid::new_v4(),
            working_dir: PathBuf::from("/work"),
        }
    }

    /// A front sees the server's commands and its own, in the order the
    /// router takes them, and every session event on its way to the server.
    #[tokio::test]
    async fn a_front_sees_every_command_and_event_the_host_handles() {
        let (routed, mut routed_rx) = mpsc::channel(8);
        let (to_uploader, mut uploaded) = mpsc::channel(8);
        let client = RemoteClient::new("http://127.0.0.1:9/api", "key").unwrap();
        let taps = tap(
            identity(),
            (String::new(), String::new()),
            client,
            routed,
            to_uploader,
            8,
            PathBuf::from("/kept/journal"),
        );
        let mut front = taps.link.observe();
        let session = Uuid::new_v4();

        // From the server's stream.
        taps.inbound
            .send(ControlCommand::CancelSession {
                session_id: session,
                answer_id: None,
            })
            .await
            .unwrap();
        // From a front.
        taps.link
            .send(ControlCommand::CloseSession {
                session_id: session,
            })
            .await
            .unwrap();
        assert!(matches!(
            routed_rx.recv().await,
            Some(ControlCommand::CancelSession { .. })
        ));
        assert!(matches!(
            routed_rx.recv().await,
            Some(ControlCommand::CloseSession { .. })
        ));
        assert!(matches!(
            front.recv().await.unwrap(),
            Observed::Command(ControlCommand::CancelSession { .. })
        ));
        assert!(matches!(
            front.recv().await.unwrap(),
            Observed::Command(ControlCommand::CloseSession { .. })
        ));

        // A session's event still reaches the uploader, and the front.
        taps.uploads
            .send(Upload::Event(Box::new(ControlEvent::Session {
                session_id: session,
                event: SessionEvent::TurnComplete,
                answer_id: Some("a1".into()),
                part: None,
                offset: None,
            })))
            .await
            .unwrap();
        taps.uploads.send(Upload::Ack(3)).await.unwrap();
        assert!(matches!(uploaded.recv().await, Some(Upload::Event(_))));
        assert!(matches!(uploaded.recv().await, Some(Upload::Ack(3))));
        match front.recv().await.unwrap() {
            Observed::Event(ControlEvent::Session {
                event: SessionEvent::TurnComplete,
                answer_id,
                ..
            }) => assert_eq!(answer_id.as_deref(), Some("a1")),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// With no front attached the host works as before.
    #[tokio::test]
    async fn nobody_watching_changes_nothing() {
        let (routed, mut routed_rx) = mpsc::channel(8);
        let (to_uploader, mut uploaded) = mpsc::channel(8);
        let client = RemoteClient::new("http://127.0.0.1:9/api", "key").unwrap();
        let taps = tap(
            identity(),
            (String::new(), String::new()),
            client,
            routed,
            to_uploader,
            8,
            PathBuf::from("/kept/journal"),
        );
        let session = Uuid::new_v4();
        taps.inbound
            .send(ControlCommand::CloseSession {
                session_id: session,
            })
            .await
            .unwrap();
        taps.uploads.send(Upload::Ack(1)).await.unwrap();
        assert!(routed_rx.recv().await.is_some());
        assert!(matches!(uploaded.recv().await, Some(Upload::Ack(1))));
    }
}
