// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A client that joins a shared host while it is still starting (sven is
//! signed in, and the host is connecting to its server): it is answered at
//! once and told so, joins the host once it runs, and is told why when it
//! does not start. An editor never waits on the server to say hello.

mod support;

use std::sync::{mpsc, Arc};
use std::time::Duration;

use agent_client_protocol::{
    Agent, ClientSideConnection, InitializeRequest, NewSessionRequest, ProtocolVersion,
};
use support::{start_host, Recorder, Server};
use sven_acp::front::{HostProgress, SignIn};
use sven_control::{ControlCommand, ControlEvent};
use sven_remote::Observed;
use tokio::sync::watch;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

fn login(server: &Server) -> sven_remote::RemoteLogin {
    sven_remote::RemoteLogin {
        server: server.base.clone(),
        control_url: format!("{}/api", server.base),
        openai_base_url: format!("{}/v1", server.base),
        mcp_url: None,
        mcp_token_url: None,
        transfer_origins: Vec::new(),
        token: "machine-key".into(),
        workspace_id: Uuid::nil(),
        workspace_name: "box".into(),
        account: "Acme".into(),
    }
}

/// A front whose host is started elsewhere, reporting through `progress`.
fn front(base: String, progress: watch::Receiver<HostProgress>) -> tokio::io::DuplexStream {
    let (agent_io, client_io) = tokio::io::duplex(1 << 20);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let sign_in = SignIn {
            default_server: base,
            machine_name: "box".into(),
            running: None,
            progress: Some(progress),
            stop: None,
            store: Box::new(|_| Ok(())),
            start: Box::new(|_| Box::pin(async { anyhow::bail!("this test signs nobody in") })),
        };
        let (read, write) = tokio::io::split(agent_io);
        let _ = runtime.block_on(sven_acp::front::serve_host_front(
            None,
            Some(sign_in),
            read.compat(),
            write.compat_write(),
        ));
    });
    client_io
}

/// What the client heard: the state its hello named, the statuses it was
/// sent, and whether a conversation then started without signing in.
struct Heard {
    hello: serde_json::Value,
    statuses: Vec<serde_json::Value>,
    started: bool,
}

/// Says hello (then `hello_done` is sent), waits until a status other than
/// `connecting` arrives, then tries to start a conversation.
fn client(
    io: tokio::io::DuplexStream,
    hello_done: mpsc::Sender<()>,
) -> std::thread::JoinHandle<Heard> {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let recorder = Recorder::default();
        let notes = Arc::clone(&recorder.notes);
        local.block_on(&runtime, async move {
            let (read, write) = tokio::io::split(io);
            let (conn, io) =
                ClientSideConnection::new(recorder, write.compat_write(), read.compat(), |f| {
                    tokio::task::spawn_local(f);
                });
            tokio::task::spawn_local(io);
            let hello = tokio::time::timeout(
                Duration::from_secs(15),
                conn.initialize(InitializeRequest::new(ProtocolVersion::V1)),
            )
            .await
            .expect("answered at once, while the host starts")
            .unwrap();
            hello_done.send(()).unwrap();
            let statuses = || -> Vec<serde_json::Value> {
                notes
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(m, _)| m == "sven/status")
                    .map(|(_, p)| p.clone())
                    .collect()
            };
            for _ in 0..400 {
                if !statuses().is_empty() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let started = conn
                .new_session(NewSessionRequest::new(std::env::temp_dir()))
                .await
                .is_ok();
            Heard {
                hello: hello.meta.unwrap()["sven.host"].clone(),
                statuses: statuses(),
                started,
            }
        })
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_is_answered_while_the_host_starts_and_joins_it_once_it_runs() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let (progress, watching) = watch::channel(HostProgress::Starting);
    let (hello_done, said_hello) = mpsc::channel();
    let heard = client(front(server.base.clone(), watching), hello_done);

    said_hello.recv_timeout(Duration::from_secs(15)).unwrap();
    let link = start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    progress.send_replace(HostProgress::Started(Box::new(link)));

    let heard = heard.join().unwrap();
    assert_eq!(heard.hello["state"], "connecting");
    assert_eq!(
        heard.statuses[0]["state"], "connected",
        "{:?}",
        heard.statuses
    );
    assert!(
        heard.started,
        "a conversation starts on the host it joined, with no sign-in"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_is_told_why_the_host_did_not_start() {
    let server = Server::start().await;
    let (progress, watching) = watch::channel(HostProgress::Starting);
    let (hello_done, said_hello) = mpsc::channel();
    let heard = client(front(server.base.clone(), watching), hello_done);

    said_hello.recv_timeout(Duration::from_secs(15)).unwrap();
    progress.send_replace(HostProgress::Failed(
        "the server refused this machine".into(),
    ));

    let heard = heard.join().unwrap();
    assert_eq!(heard.hello["state"], "connecting");
    assert_eq!(heard.statuses[0]["state"], "failed");
    assert_eq!(
        heard.statuses[0]["message"],
        "the server refused this machine"
    );
    assert!(!heard.started, "nothing runs without a host");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_whose_sign_in_the_server_refuses_is_sent_to_sign_in_again() {
    let server = Server::start().await;
    let (progress, watching) = watch::channel(HostProgress::Starting);
    let (hello_done, said_hello) = mpsc::channel();
    let heard = client(front(server.base.clone(), watching), hello_done);

    said_hello.recv_timeout(Duration::from_secs(15)).unwrap();
    progress.send_replace(HostProgress::Refused(
        "the server does not accept this host's token".into(),
    ));

    let heard = heard.join().unwrap();
    assert_eq!(heard.statuses[0]["state"], "signed_out");
    assert_eq!(
        heard.statuses[0]["reason"],
        "the server does not accept this host's token"
    );
    assert!(!heard.started);
}

/// Says hello on `io` and stays until the host's slash commands have been
/// told, bounded only against a hang; opens no conversation. Everything told.
fn told_with_no_conversation(io: tokio::io::DuplexStream) -> Vec<(String, serde_json::Value)> {
    let recorder = Recorder::default();
    let notes = Arc::clone(&recorder.notes);
    let heard = Arc::clone(&notes);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async move {
            let (read, write) = tokio::io::split(io);
            let (conn, io) =
                ClientSideConnection::new(recorder, write.compat_write(), read.compat(), |f| {
                    tokio::task::spawn_local(f);
                });
            tokio::task::spawn_local(io);
            let mut meta = serde_json::Map::new();
            meta.insert("sven.events".into(), serde_json::json!(true));
            conn.initialize(InitializeRequest::new(ProtocolVersion::V1).meta(meta))
                .await
                .unwrap();
            for _ in 0..300 {
                if names_commands(&heard.lock().unwrap()) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
    })
    .join()
    .unwrap();
    let notes = notes.lock().unwrap();
    notes.clone()
}

fn names_commands(notes: &[(String, serde_json::Value)]) -> bool {
    notes.iter().any(|(m, p)| {
        m == "sven/host_event"
            && p["event"]["type"] == "slash_commands"
            && p["event"]["commands"].is_array()
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_is_told_the_hosts_slash_commands_before_it_opens_a_conversation() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let link = start_host(
        login(&server),
        work.path().canonicalize().unwrap(),
        kept.path().to_path_buf(),
    )
    .await
    .unwrap();
    let mut observed = link.observe();
    let (progress, watching) = watch::channel(HostProgress::Started(Box::new(link)));
    let io = front(server.base.clone(), watching);
    // The slow editor: the front asked the host for its commands and was
    // answered before the client says who it is, so nobody was there to be told.
    // (The host also lists them by itself once, when it attaches.)
    while !matches!(
        observed.recv().await.unwrap(),
        Observed::Command(ControlCommand::ListSlashCommands)
    ) {}
    while !matches!(
        observed.recv().await.unwrap(),
        Observed::Event(ControlEvent::SlashCommands { .. })
    ) {}
    let notes = told_with_no_conversation(io);
    drop(progress);
    assert!(
        names_commands(&notes),
        "the commands came with no conversation open: {notes:?}"
    );
}
