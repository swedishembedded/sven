// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The host front end to end: a real `sven rc` host (mock model) connected to
//! a scripted remote-control server, and an ACP client on its front. The
//! conversation lives at the server and is answered by the host whichever
//! side writes to it.

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::{
    Agent, ClientSideConnection, ContentBlock, InitializeRequest, NewSessionRequest, PromptRequest,
    ProtocolVersion, SessionUpdate, StopReason,
};
use support::{eventually, mock_config, start_host, Recorder, Server};
use sven_control::ControlCommand;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conversation_is_driven_from_acp_and_from_the_server_alike() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let config = mock_config();
    let login = sven_remote::RemoteLogin {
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
    };
    let (hand, link) = tokio::sync::oneshot::channel();
    tokio::spawn(sven_remote::run_host(sven_remote::HostOptions {
        config: Arc::new(config),
        working_dir: work.path().canonicalize().unwrap(),
        login,
        sessions: sven_remote::SessionStore::new(kept.path()),
        hosted: false,
        wide_access: false,
        shared_workdir: false,
        share_reach: sven_remote::ShareReach::WorkingDirectory,
        terminal: false,
        preview: false,
        report_usage: false,
        client: sven_control::presence::ClientKind::Machine,
        link: Some(hand),
    }));
    let link = tokio::time::timeout(Duration::from_secs(20), link)
        .await
        .expect("the host attached")
        .unwrap();

    // The front on one end of a pipe, the client on the other, each on a
    // thread of its own (ACP connections are not `Send`).
    let (agent_io, client_io) = tokio::io::duplex(1 << 20);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (read, write) = tokio::io::split(agent_io);
        let _ = runtime.block_on(sven_acp::front::serve_host_front(
            Some(link),
            None,
            read.compat(),
            write.compat_write(),
        ));
    });
    let recorder = Recorder::default();
    let observed = recorder.clone();
    let (result_tx, result_rx) = std::sync::mpsc::channel::<(String, StopReason)>();
    let web = server.clone();
    let client_thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async move {
            let (read, write) = tokio::io::split(client_io);
            let (conn, io) =
                ClientSideConnection::new(recorder, write.compat_write(), read.compat(), |f| {
                    tokio::task::spawn_local(f);
                });
            tokio::task::spawn_local(io);
            let hello = conn
                .initialize(InitializeRequest::new(ProtocolVersion::V1))
                .await
                .unwrap();
            // The extension methods the front answers, by wire name.
            assert_eq!(
                hello.meta.as_ref().unwrap()["sven.extensions"],
                serde_json::json!([
                    "_sven/conversation/steer",
                    "_sven/conversation/archive",
                    "_sven/conversation/unarchive",
                    "_sven/attach/choices",
                    "_sven/attach/content",
                    "_sven/loop/command",
                    "_sven/loop/plan_view",
                    "_sven/journal/read",
                    "_sven/journal/entry"
                ])
            );
            let session = conn
                .new_session(NewSessionRequest::new(std::env::temp_dir()))
                .await
                .unwrap()
                .session_id;
            // Steering a session where no turn runs is refused.
            let raw = serde_json::value::to_raw_value(
                &serde_json::json!({"sessionId": session.0, "text": "use the other file"}),
            )
            .unwrap();
            assert!(conn
                .ext_method(agent_client_protocol::ExtRequest::new(
                    sven_acp::front::STEER_METHOD,
                    raw.into(),
                ))
                .await
                .is_err());
            // The person picks a model in the editor's picker.
            let raw = serde_json::value::to_raw_value(
                &serde_json::json!({"sessionId": session.0, "model": "picked-model"}),
            )
            .unwrap();
            conn.ext_method(agent_client_protocol::ExtRequest::new(
                sven_acp::front::SET_MODEL_METHOD,
                raw.into(),
            ))
            .await
            .unwrap();
            let answered = conn
                .prompt(PromptRequest::new(
                    session.clone(),
                    vec![ContentBlock::from("hello from the editor")],
                ))
                .await
                .unwrap();
            result_tx
                .send((session.0.to_string(), answered.stop_reason))
                .unwrap();
            // Keep the connection while the server's turn is watched.
            tokio::time::sleep(Duration::from_secs(10)).await;
        });
    });

    let (session, stop) = tokio::task::spawn_blocking(move || {
        result_rx.recv_timeout(Duration::from_secs(30)).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(stop, StopReason::EndTurn, "the editor's turn ended");
    let id: Uuid = session.parse().unwrap();
    assert_eq!(
        *server.started.lock().unwrap(),
        [id],
        "the conversation was started at the server, with the editor's id"
    );
    assert_eq!(
        observed.agent_text(&session),
        "Hello from the model.",
        "the answer streamed, all of it before the prompt ended"
    );
    assert!(
        observed
            .updates
            .lock()
            .unwrap()
            .iter()
            .any(|n| n.session_id.0.as_ref() == session
                && matches!(&n.update, SessionUpdate::AvailableCommandsUpdate(u)
                if u.available_commands.iter().any(|c| c.name == "compact"))),
        "the slash commands the host runs are offered to the editor"
    );
    assert_eq!(
        *server.models.lock().unwrap(),
        [Some("picked-model".to_string())],
        "the message named the model the person picked"
    );
    assert!(
        observed.user_texts(&session).is_empty(),
        "the editor's own message is not echoed back to it"
    );

    // Someone writes in the server's interface: the editor sees the
    // message and the answer.
    web.open(id);
    web.send(ControlCommand::SendInput {
        invoke: None,
        session_id: id,
        text: "and from the phone".into(),
        answer_id: Some("web-answer".into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        author: None,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        traceparent: None,
        tracestate: None,
    });
    let before = observed.agent_chunks(&session);
    eventually("the server's turn reached the editor", || {
        observed.user_texts(&session) == ["and from the phone"]
            && observed.agent_chunks(&session) > before
    })
    .await;

    // Every turn reached the server too, whichever side started it.
    eventually("both turns were uploaded", || {
        server
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e["event"] == "TurnComplete")
            .count()
            >= 2
    })
    .await;
    drop(client_thread);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_signs_in_through_the_front_and_the_host_starts() {
    let server = Server::start().await;
    let work = tempfile::tempdir().unwrap();
    let kept = tempfile::tempdir().unwrap();
    let work_dir = work.path().canonicalize().unwrap();
    let kept_dir = kept.path().to_path_buf();
    let stored: Arc<Mutex<Vec<String>>> = Arc::default();
    let stored_in = Arc::clone(&stored);
    let base = server.base.clone();
    let handle = tokio::runtime::Handle::current();

    let (agent_io, client_io) = tokio::io::duplex(1 << 20);
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let sign_in = sven_acp::front::SignIn {
            default_server: base,
            machine_name: "box".into(),
            running: None,
            progress: None,
            stop: None,
            store: Box::new(move |login| {
                stored_in.lock().unwrap().push(login.token.clone());
                Ok(())
            }),
            start: Box::new(move |login| {
                let (work, kept, handle) = (work_dir.clone(), kept_dir.clone(), handle.clone());
                Box::pin(async move {
                    handle
                        .spawn(start_host(login, work, kept))
                        .await
                        .map_err(anyhow::Error::from)?
                })
            }),
        };
        let (read, write) = tokio::io::split(agent_io);
        let _ = runtime.block_on(sven_acp::front::serve_host_front(
            None,
            Some(sign_in),
            read.compat(),
            write.compat_write(),
        ));
    });

    let recorder = Recorder::default();
    let notes = Arc::clone(&recorder.notes);
    #[cfg(feature = "voice")]
    let heard_notes = Arc::clone(&notes);
    let outcome = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, async move {
            let (read, write) = tokio::io::split(client_io);
            let (conn, io) =
                ClientSideConnection::new(recorder, write.compat_write(), read.compat(), |f| {
                    tokio::task::spawn_local(f);
                });
            tokio::task::spawn_local(io);
            let hello = conn
                .initialize(InitializeRequest::new(ProtocolVersion::V1))
                .await
                .unwrap();
            let methods: Vec<String> = hello
                .auth_methods
                .iter()
                .map(|m| m.id().0.to_string())
                .collect();
            let state = hello.meta.as_ref().unwrap()["sven.host"]["state"].clone();
            let before = conn
                .new_session(NewSessionRequest::new(std::env::temp_dir()))
                .await
                .map(|_| ());
            let mut meta = serde_json::Map::new();
            meta.insert("paste".into(), serde_json::json!(true));
            conn.authenticate(
                agent_client_protocol::AuthenticateRequest::new(sven_acp::front::SIGN_IN_METHOD)
                    .meta(meta),
            )
            .await
            .unwrap();
            let after = conn
                .new_session(NewSessionRequest::new(std::env::temp_dir()))
                .await
                .map(|_| ());
            // Dictation runs in sven, on the microphone of the machine it
            // runs on; this one may have none, which it says.
            #[cfg(feature = "voice")]
            {
                for method in [
                    sven_acp::front::VOICE_START_METHOD,
                    sven_acp::front::VOICE_CANCEL_METHOD,
                ] {
                    let raw = serde_json::value::to_raw_value(&serde_json::json!({})).unwrap();
                    conn.ext_method(agent_client_protocol::ExtRequest::new(method, raw.into()))
                        .await
                        .unwrap();
                    // Dictation is cancelled only once it has told the client
                    // what it heard, or that it cannot; bounded against a hang.
                    if method == sven_acp::front::VOICE_START_METHOD {
                        for _ in 0..300 {
                            let told = heard_notes
                                .lock()
                                .unwrap()
                                .iter()
                                .any(|(m, _)| m == sven_acp::front::VOICE_EVENT_METHOD);
                            if told {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
            }
            (methods, state, before, after)
        })
    })
    .join()
    .unwrap();
    let (methods, state, before, after) = outcome;
    assert_eq!(methods, [sven_acp::front::SIGN_IN_METHOD]);
    assert_eq!(state, "signed_out");
    assert_eq!(
        before.unwrap_err().code,
        agent_client_protocol::ErrorCode::AuthRequired,
        "nothing runs before the person signed in"
    );
    after.expect("after signing in, a conversation starts at the server");
    assert_eq!(
        *stored.lock().unwrap(),
        ["machine-key"],
        "the sign-in was kept"
    );
    let notes = notes.lock().unwrap();
    assert!(
        notes
            .iter()
            .any(|(m, p)| m == sven_acp::front::AUTH_OPEN_METHOD
                && p["url"]
                    .as_str()
                    .is_some_and(|u| u.contains("/connect/sven/authorize"))),
        "the client was asked to open the sign-in page: {notes:?}"
    );
    assert!(
        notes
            .iter()
            .any(|(m, p)| m == "sven/status" && p["state"] == "connected"),
        "the client was told the host runs"
    );
    #[cfg(feature = "voice")]
    assert!(
        notes
            .iter()
            .any(|(m, p)| m == sven_acp::front::VOICE_EVENT_METHOD && p["kind"].is_string()),
        "the dictation told the client what it heard, or that it cannot: {notes:?}"
    );
}
