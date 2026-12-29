// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What the host front's tests share: a scripted remote-control server, an
//! ACP client that records what it is told, and a real host (mock model)
//! started for a sign-in. Each test file uses part of it.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol::{
    Client, ContentBlock, RequestPermissionRequest, RequestPermissionResponse, SessionNotification,
    SessionUpdate,
};
use sven_control::remote::{CommandEnvelope, EventBatch};
use sven_control::ControlCommand;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use uuid::Uuid;

const ENVIRONMENT: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";

/// The scripted server: conversations it was asked to start, the commands
/// it streams to the host, and the events the host uploaded.
#[derive(Clone)]
pub struct Server {
    pub base: String,
    pub commands: broadcast::Sender<CommandEnvelope>,
    pub seq: Arc<Mutex<u64>>,
    pub started: Arc<Mutex<Vec<Uuid>>>,
    pub events: Arc<Mutex<Vec<serde_json::Value>>>,
    /// The model each posted message named, if any.
    pub models: Arc<Mutex<Vec<Option<String>>>>,
    /// The usage reports the host posted: the request target and the body.
    pub usage: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            commands: broadcast::channel(64).0,
            seq: Arc::default(),
            started: Arc::default(),
            events: Arc::default(),
            models: Arc::default(),
            usage: Arc::default(),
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
    pub fn send(&self, command: ControlCommand) {
        let seq = {
            let mut seq = self.seq.lock().unwrap();
            *seq += 1;
            *seq
        };
        let _ = self.commands.send(CommandEnvelope { seq, command });
    }

    /// Opens `session` on the host and names its model, as the service does
    /// before every input.
    pub fn open(&self, session: Uuid) {
        self.send(ControlCommand::NewSession {
            id: session,
            working_dir: None,
            history: Vec::new(),
            replace_history: false,
            reply_language: None,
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
            ("POST", "/api/environment/usage") => {
                self.usage.lock().unwrap().push((target.clone(), body));
                "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            }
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
                    invoke: None,
                    session_id: session,
                    text: body["text"].as_str().unwrap_or_default().into(),
                    answer_id: Some(answer.to_string()),
                    attachments: Vec::new(),
                    steer: false,
                    ask_every_tool: false,
                    author: None,
                    ocr_model: None,
                    mentioned_connectors: Vec::new(),
                    traceparent: None,
                    tracestate: None,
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
pub struct Recorder {
    pub updates: Arc<Mutex<Vec<SessionNotification>>>,
    pub notes: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    /// Told after each notification is kept, so a test waits for what it
    /// expects instead of sleeping.
    pub changed: Arc<tokio::sync::Notify>,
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
        self.changed.notify_one();
        Ok(())
    }
}

impl Recorder {
    pub fn user_texts(&self, session: &str) -> Vec<String> {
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

    pub fn agent_text(&self, session: &str) -> String {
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

    pub fn agent_chunks(&self, session: &str) -> usize {
        self.updates
            .lock()
            .unwrap()
            .iter()
            .filter(|n| &*n.session_id.0 == session)
            .filter(|n| matches!(n.update, SessionUpdate::AgentMessageChunk(_)))
            .count()
    }
}

pub fn mock_config() -> sven_bootstrap::Config {
    let mut config = sven_bootstrap::Config::default();
    config.model.provider = "mock".into();
    config.model.name = "mock-model".into();
    config
}

/// Starts a host for `login` in `work`, keeping sessions in `kept`.
pub async fn start_host(
    login: sven_remote::RemoteLogin,
    work: std::path::PathBuf,
    kept: std::path::PathBuf,
) -> anyhow::Result<sven_remote::HostLink> {
    start_host_reporting(login, work, kept, false).await
}

/// [`start_host`] for a host that does, or does not, report its machine's
/// load.
pub async fn start_host_reporting(
    login: sven_remote::RemoteLogin,
    work: std::path::PathBuf,
    kept: std::path::PathBuf,
    report_usage: bool,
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
        terminal: false,
        preview: false,
        report_usage,
        client: sven_control::presence::ClientKind::Machine,
        link: Some(hand),
    }));
    Ok(tokio::time::timeout(Duration::from_secs(20), link).await??)
}

pub async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..300 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting until {what}");
}
