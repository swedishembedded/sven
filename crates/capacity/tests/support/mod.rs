// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A scripted remote-control server on loopback for the self-test: what a
//! signed-in `sven rc` host talks to (discovery, start credential, attach,
//! command stream, event uploads) and the model API a hosted host answers
//! with. It keeps what it was told, and the test waits on those facts, never
//! on the clock.
//!
//! A start credential that begins with `refuse` is answered `429` (a server
//! at its limit); every other one is traded for the token `tok-<credential>`.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_control::remote::{CommandEnvelope, EventBatch};
use sven_control::{ControlCommand, ControlEvent};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use uuid::Uuid;

const ENVIRONMENT: &str = "0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01";

#[derive(Default)]
struct State {
    /// Commands per host token, in the order they were sent.
    commands: Mutex<HashMap<String, Vec<CommandEnvelope>>>,
    /// Where each host that attached said it works (`hosted` for a hosted one).
    attached: Mutex<HashMap<String, String>>,
    completed: Mutex<HashSet<Uuid>>,
    requests: AtomicUsize,
    model_calls: AtomicUsize,
    changed: Notify,
}

#[derive(Clone)]
pub struct Server {
    pub base: String,
    state: Arc<State>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            base: format!("http://{}", listener.local_addr().unwrap()),
            state: Arc::default(),
        };
        let serving = server.clone();
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let serving = serving.clone();
                tokio::spawn(async move { serving.answer(stream).await });
            }
        });
        server
    }

    /// Every request any client made.
    pub fn requests(&self) -> usize {
        self.state.requests.load(Ordering::SeqCst)
    }

    pub fn model_calls(&self) -> usize {
        self.state.model_calls.load(Ordering::SeqCst)
    }

    /// The `path` each host that attached said it works in, by token.
    pub fn attached(&self) -> HashMap<String, String> {
        self.state.attached.lock().unwrap().clone()
    }

    /// Queues `command` for the host of `token`.
    pub fn send(&self, token: &str, command: ControlCommand) {
        let mut all = self.state.commands.lock().unwrap();
        let log = all.entry(token.to_string()).or_default();
        let seq = log.len() as u64 + 1;
        log.push(CommandEnvelope { seq, command });
        drop(all);
        self.state.changed.notify_waiters();
    }

    /// Returns once `done` holds of the server's facts.
    pub async fn until(&self, mut done: impl FnMut(&Self) -> bool) {
        loop {
            let changed = self.state.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if done(self) {
                return;
            }
            changed.await;
        }
    }

    /// Returns once a host uploaded the end of a turn of `session`.
    pub async fn turn_completed(&self, session: Uuid) {
        self.until(|s| s.state.completed.lock().unwrap().contains(&session))
            .await;
    }

    async fn answer(&self, stream: tokio::net::TcpStream) {
        self.state.requests.fetch_add(1, Ordering::SeqCst);
        let (read, mut write) = stream.into_split();
        let mut reader = BufReader::new(read);
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let target = parts.next().unwrap_or_default().to_string();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let (path, query) = (path.to_string(), query.to_string());
        let (mut length, mut bearer) = (0usize, String::new());
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if line.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = line.trim().split_once(": ") {
                if k.eq_ignore_ascii_case("content-length") {
                    length = v.parse().unwrap();
                } else if k.eq_ignore_ascii_case("authorization") {
                    bearer = v.trim_start_matches("Bearer ").to_string();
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
                    "control_url": format!("{base}/api"),
                    "openai_base_url": format!("{base}/v1"),
                }),
            ),
            ("POST", "/api/start") if bearer.starts_with("refuse") => json(
                "429 Too Many Requests",
                serde_json::json!({"error": "the server admits no more hosts", "code": "capacity"}),
            ),
            ("POST", "/api/start") => json(
                "200 OK",
                serde_json::json!({
                    "token": format!("tok-{bearer}"),
                    "workspace_id": Uuid::nil(),
                    "workspace_name": "box",
                    "account": "Acme",
                    "expires_at": "later",
                }),
            ),
            ("GET", "/api/whoami") => json(
                "200 OK",
                serde_json::json!({"workspace_id": Uuid::nil(), "workspace_name": "box", "account": "Acme"}),
            ),
            ("POST", "/api/environment") => {
                let at = body["path"].as_str().unwrap_or_default().to_string();
                self.state.attached.lock().unwrap().insert(bearer, at);
                self.state.changed.notify_waiters();
                json("200 OK", serde_json::json!({"environment_id": ENVIRONMENT}))
            }
            ("DELETE", "/api/environment") => json("200 OK", serde_json::json!({})),
            ("POST", "/api/events") => {
                let batch: EventBatch = serde_json::from_value(body).unwrap();
                let mut completed = self.state.completed.lock().unwrap();
                for envelope in batch.events {
                    if let ControlEvent::Session {
                        session_id,
                        event: sven_vocab::SessionEvent::TurnComplete,
                        ..
                    } = envelope.event
                    {
                        completed.insert(session_id);
                    }
                }
                drop(completed);
                self.state.changed.notify_waiters();
                "HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".into()
            }
            ("GET", "/api/commands") => {
                let after: u64 = query
                    .split('&')
                    .find_map(|pair| pair.strip_prefix("after="))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                self.stream_commands(&mut write, &bearer, after).await;
                return;
            }
            ("POST", "/v1/chat/completions") => {
                self.state.model_calls.fetch_add(1, Ordering::SeqCst);
                let mut frames = String::new();
                for word in ["Hello", " from", " the", " scripted", " model."] {
                    let chunk = serde_json::json!({"id": "c", "object": "chat.completion.chunk",
                        "choices": [{"index": 0, "delta": {"content": word}}]});
                    frames.push_str(&format!("data: {chunk}\n\n"));
                }
                let last = serde_json::json!({"id": "c", "object": "chat.completion.chunk",
                    "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}});
                frames.push_str(&format!("data: {last}\n\ndata: [DONE]\n\n"));
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{frames}"
                )
            }
            _ => json("404 Not Found", serde_json::json!({})),
        };
        let _ = write.write_all(reply.as_bytes()).await;
    }

    /// The commands of `token` after `after`, then each as it is sent, with a
    /// keep-alive when nothing is.
    async fn stream_commands(
        &self,
        write: &mut tokio::net::tcp::OwnedWriteHalf,
        token: &str,
        after: u64,
    ) {
        let head =
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
        if write.write_all(head.as_bytes()).await.is_err() {
            return;
        }
        let mut next = after;
        loop {
            let changed = self.state.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let due: Vec<CommandEnvelope> = self
                .state
                .commands
                .lock()
                .unwrap()
                .get(token)
                .map(|log| log.iter().filter(|c| c.seq > next).cloned().collect())
                .unwrap_or_default();
            let mut frames = String::new();
            for command in &due {
                next = command.seq;
                frames.push_str(&format!(
                    "id: {}\ndata: {}\n\n",
                    command.seq,
                    serde_json::to_string(command).unwrap()
                ));
            }
            if frames.is_empty() {
                tokio::select! {
                    () = &mut changed => {}
                    () = tokio::time::sleep(Duration::from_secs(5)) => frames.push_str(": keep-alive\n\n"),
                }
            }
            if !frames.is_empty() && write.write_all(frames.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}
