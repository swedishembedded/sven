// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The host front end to end: a real `sven rc` host (mock model) connected to
//! a scripted remote-control server, and an ACP client on its front. The
//! conversation lives at the server and is answered by the host whichever
//! side writes to it.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::{
    Agent, Client, ClientSideConnection, ContentBlock, InitializeRequest, NewSessionRequest,
    PromptRequest, ProtocolVersion, RequestPermissionRequest, RequestPermissionResponse,
    SessionNotification, SessionUpdate, StopReason,
};
use sven_control::remote::{CommandEnvelope, EventBatch};
use sven_control::ControlCommand;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
use uuid::Uuid;

const ENVIRONMENT: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";

/// The scripted server: conversations it was asked to start, the commands
/// it streams to the host, and the events the host uploaded.
#[derive(Clone)]
struct Server {
    base: String,
    commands: broadcast::Sender<CommandEnvelope>,
    seq: Arc<Mutex<u64>>,
    started: Arc<Mutex<Vec<Uuid>>>,
    events: Arc<Mutex<Vec<serde_json::Value>>>,
    /// The model each posted message named, if any.
    models: Arc<Mutex<Vec<Option<String>>>>,
}

impl Server {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            commands: broadcast::channel(64).0,
            seq: Arc::default(),
            started: Arc::default(),
            events: Arc::default(),
            models: Arc::default(),
        };
        let serving = server.clone();
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let serving = serving.clone();
                tokio::spawn(async move { serving.answer(stream).await });
            }
        });
        server
    }

    /// Queues `command` on the host's command stream, as the server does
    /// when a person writes in its interface.
    fn send(&self, command: ControlCommand) {
        let seq = {
            let mut seq = self.seq.lock().unwrap();
            *seq += 1;
            *seq
        };
        let _ = self.commands.send(CommandEnvelope { seq, command });
    }

    /// Opens `session` on the host and names its model, as the service does
    /// before every input.
    fn open(&self, session: Uuid) {
        self.send(ControlCommand::NewSession {
            id: session,
            mode: sven_vocab::AgentMode::Agent,
            working_dir: None,
            history: Vec::new(),
            replace_history: false,
        });
        self.send(ControlCommand::SetModel {
            session_id: session,
            model: "mock-model".into(),
        });
    }

    async fn answer(&self, stream: tokio::net::TcpStream) {
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let target = parts.next().unwrap_or_default().to_string();
        let path = target.split('?').next().unwrap_or_default().to_string();
        let mut length = 0usize;
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = line.trim().split_once(": ") {
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.parse().unwrap();
                }
            }
        }
        let mut body = vec![0u8; length];
        reader.read_exact(&mut body).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();

        let json = |status: &str, value: serde_json::Value| {
            let text = value.to_string();
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            )
        };
        let base = &self.base;
        let reply = match (method.as_str(), path.as_str()) {
            ("GET", "/.well-known/sven-remote") => json(
                "200 OK",
                serde_json::json!({
                    "protocol_version": 1,
                    "authorize_url": format!("{base}/connect/sven"),
                    "authorization_endpoint": format!("{base}/connect/sven/authorize"),
                    "token_endpoint": format!("{base}/api/token"),
                    "code_display_uri": format!("{base}/connect/sven/code"),
                    "control_url": format!("{base}/api"),
                    "openai_base_url": format!("{base}/v1"),
                }),
            ),
            ("POST", "/api/token") => {
                if body["code"] == "PASTED-CODE" {
                    json(
                        "200 OK",
                        serde_json::json!({"token": "machine-key", "account": "Acme"}),
                    )
                } else {
                    json(
                        "400 Bad Request",
                        serde_json::json!({"error": "invalid_grant"}),
                    )
                }
            }
            ("GET", "/api/whoami") => json(
                "200 OK",
                serde_json::json!({"workspace_id": Uuid::nil(), "workspace_name": "box", "account": "Acme"}),
            ),
            ("POST", "/api/environment") => {
                json("200 OK", serde_json::json!({"environment_id": ENVIRONMENT}))
            }
            ("DELETE", "/api/environment") => json("200 OK", serde_json::json!({})),
            ("POST", "/api/events") => {
                let batch: EventBatch = serde_json::from_value(body).unwrap();
                let mut events = self.events.lock().unwrap();
                events.extend(
                    batch
                        .events
                        .into_iter()
                        .map(|e| serde_json::to_value(e.event).unwrap()),
                );
                "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            }
            ("POST", "/api/conversations") => {
                let id: Uuid = body["id"].as_str().unwrap().parse().unwrap();
                self.started.lock().unwrap().push(id);
                json(
                    "201 Created",
                    serde_json::json!({"id": id, "model": "mock-model"}),
                )
            }
            ("GET", "/api/commands") => {
                let mut commands = self.commands.subscribe();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
                if write.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                loop {
                    let frame = tokio::select! {
                        command = commands.recv() => match command {
                            Ok(command) => format!(
                                "id: {}\ndata: {}\n\n",
                                command.seq,
                                serde_json::to_string(&command).unwrap()
                            ),
                            Err(_) => return,
                        },
                        () = tokio::time::sleep(Duration::from_secs(5)) => ": keep-alive\n\n".into(),
                    };
                    if write.write_all(frame.as_bytes()).await.is_err() {
                        return;
                    }
                }
            }
            ("POST", "/v1/chat/completions") => {
                // The model: one short answer, streamed as OpenAI streams it.
                let mut frames = String::new();
                for word in ["Hello", " from", " the", " model."] {
                    let chunk = serde_json::json!({"id": "c", "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": {"content": word}}]});
                    frames.push_str(&format!("data: {chunk}\n\n"));
                }
                let last = serde_json::json!({"id": "c", "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 4, "total_tokens": 14}});
                frames.push_str(&format!("data: {last}\n\ndata: [DONE]\n\n"));
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{frames}"
                )
            }
            ("POST", p) if p.ends_with("/messages") => {
                let session: Uuid = p.split('/').nth(3).unwrap().parse().unwrap();
                let answer = Uuid::new_v4();
                self.models
                    .lock()
                    .unwrap()
                    .push(body["model"].as_str().map(str::to_string));
                // As the service asks a host to answer a message.
                self.open(session);
                self.send(ControlCommand::SendInput {
                    session_id: session,
                    text: body["text"].as_str().unwrap_or_default().into(),
                    answer_id: Some(answer.to_string()),
                    attachments: Vec::new(),
                    steer: false,
                    ask_every_tool: false,
                    ocr_model: None,
                    mentioned_connectors: Vec::new(),
                });
                json("202 Accepted", serde_json::json!({"message_id": answer}))
            }
            _ => json("404 Not Found", serde_json::json!({})),
        };
        let _ = write.write_all(reply.as_bytes()).await;
    }
}

/// An ACP client that keeps what it is told.
#[derive(Clone, Default)]
struct Recorder {
    updates: Arc<Mutex<Vec<SessionNotification>>>,
    notes: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

#[async_trait::async_trait(?Send)]
impl Client for Recorder {
    async fn request_permission(
        &self,
        _args: RequestPermissionRequest,
    ) -> agent_client_protocol::Result<RequestPermissionResponse> {
        Err(agent_client_protocol::Error::method_not_found())
    }

    async fn session_notification(
        &self,
        args: SessionNotification,
    ) -> agent_client_protocol::Result<()> {
        self.updates.lock().unwrap().push(args);
        Ok(())
    }

    async fn ext_method(
        &self,
        args: agent_client_protocol::ExtRequest,
    ) -> agent_client_protocol::Result<agent_client_protocol::ExtResponse> {
        assert_eq!(&*args.method, sven_acp::front::AUTH_CODE_METHOD);
        // The person pasted the code the server's page showed.
        let raw =
            serde_json::value::to_raw_value(&serde_json::json!({"code": "PASTED-CODE"})).unwrap();
        Ok(agent_client_protocol::ExtResponse::new(raw.into()))
    }

    async fn ext_notification(
        &self,
        args: agent_client_protocol::ExtNotification,
    ) -> agent_client_protocol::Result<()> {
        let params = serde_json::from_str(args.params.get()).unwrap_or_default();
        self.notes
            .lock()
            .unwrap()
            .push((args.method.to_string(), params));
        Ok(())
    }
}

impl Recorder {
    fn user_texts(&self, session: &str) -> Vec<String> {
        self.updates
            .lock()
            .unwrap()
            .iter()
            .filter(|n| &*n.session_id.0 == session)
            .filter_map(|n| match &n.update {
                SessionUpdate::UserMessageChunk(chunk) => match &chunk.content {
                    ContentBlock::Text(t) => Some(t.text.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn agent_text(&self, session: &str) -> String {
        self.updates
            .lock()
            .unwrap()
            .iter()
            .filter(|n| &*n.session_id.0 == session)
            .filter_map(|n| match &n.update {
                SessionUpdate::AgentMessageChunk(chunk) => match &chunk.content {
                    ContentBlock::Text(t) => Some(t.text.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn agent_chunks(&self, session: &str) -> usize {
        self.updates
            .lock()
            .unwrap()
            .iter()
            .filter(|n| &*n.session_id.0 == session)
            .filter(|n| matches!(n.update, SessionUpdate::AgentMessageChunk(_)))
            .count()
    }
}

fn mock_config() -> sven_bootstrap::Config {
    let mut config = sven_bootstrap::Config::default();
    config.model.provider = "mock".into();
    config.model.name = "mock-model".into();
    config
}

/// Starts a host for `login` in `work`, keeping sessions in `kept`.
async fn start_host(
    login: sven_remote::RemoteLogin,
    work: std::path::PathBuf,
    kept: std::path::PathBuf,
) -> anyhow::Result<sven_remote::HostLink> {
    let (hand, link) = tokio::sync::oneshot::channel();
    tokio::spawn(sven_remote::run_host(sven_remote::HostOptions {
        config: Arc::new(mock_config()),
        working_dir: work,
        login,
        sessions: sven_remote::SessionStore::new(kept),
        hosted: false,
        wide_access: false,
        shared_workdir: false,
        share_reach: sven_remote::ShareReach::WorkingDirectory,
        link: Some(hand),
    }));
    Ok(tokio::time::timeout(Duration::from_secs(20), link).await??)
}

async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting until {what}");
}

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
            conn.initialize(InitializeRequest::new(ProtocolVersion::V1))
                .await
                .unwrap();
            let session = conn
                .new_session(NewSessionRequest::new(std::env::temp_dir()))
                .await
                .unwrap()
                .session_id;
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
        session_id: id,
        text: "and from the phone".into(),
        answer_id: Some("web-answer".into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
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
                    tokio::time::sleep(Duration::from_secs(2)).await;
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
