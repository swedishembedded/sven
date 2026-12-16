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
//!
//! It also serves the chat interface a person's message reaches a hosted
//! agent through (`POST /api/chat/messages`, the answer read from
//! `GET /api/chat/conversations/<id>`), always with the same pinned answer,
//! and [`McpServer`] is a scripted MCP server over Streamable HTTP.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
    /// How many times a host attached (told the server where it works).
    attaches: AtomicUsize,
    /// Every event any host uploaded, in the order they arrived.
    events: Mutex<Vec<ControlEvent>>,
    /// What the model API answers, when the last message of the person says so.
    model_rules: Mutex<Vec<(String, ModelReply)>>,
    /// Whether answers to chat messages end their stream before the answer does.
    cut_chat_streams: AtomicBool,
    chat_messages: Mutex<Vec<ChatMessage>>,
    /// Chat answers still being written: how many more reads say so, by message id.
    streaming: Mutex<HashMap<String, usize>>,
    changed: Notify,
}

/// What the scripted model API answers a request with.
#[derive(Debug, Clone)]
pub enum ModelReply {
    Text(String),
    /// One tool call of the agent's own tools, once; after its result the
    /// model answers as it does without a rule.
    ToolCall {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
}

/// What the answer of the scripted chat interface says.
pub const CHAT_ANSWER: &str =
    "Implemented the optional name, extended tests/test-hello.sh, and committed on agent-work.";

/// A message a person sent through the chat interface.
#[derive(Debug, Clone)]
pub struct ChatMessage {
    pub cookie: String,
    pub conversation_id: String,
    pub text: String,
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

    /// From now on the model API answers a request whose last message from the
    /// person contains `when` with `reply` (the first rule that fits; a
    /// tool call only while its result is not yet in the conversation).
    pub fn model_says(&self, when: &str, reply: ModelReply) {
        self.state
            .model_rules
            .lock()
            .unwrap()
            .push((when.to_string(), reply));
    }

    /// How many times a host attached, a restarted one again.
    pub fn attaches(&self) -> usize {
        self.state.attaches.load(Ordering::SeqCst)
    }

    /// Every event hosts uploaded, in the order they arrived.
    pub fn events(&self) -> Vec<ControlEvent> {
        self.state.events.lock().unwrap().clone()
    }

    /// Forgets the commands sent to the host of `token`: a host that starts
    /// again asks the stream from its start and must not be sent them anew.
    pub fn forget_commands(&self, token: &str) {
        self.state.commands.lock().unwrap().remove(token);
    }

    /// Every chat message sent, in the order they arrived.
    pub fn chat_messages(&self) -> Vec<ChatMessage> {
        self.state.chat_messages.lock().unwrap().clone()
    }

    /// From now on a chat answer's stream ends before the answer does: the
    /// reader finds it STREAMING once, then done.
    pub fn cut_chat_streams(&self) {
        self.state.cut_chat_streams.store(true, Ordering::SeqCst);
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
        let (mut length, mut bearer, mut cookie) = (0usize, String::new(), String::new());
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
                } else if k.eq_ignore_ascii_case("cookie") {
                    cookie = v.to_string();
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
                self.state.attaches.fetch_add(1, Ordering::SeqCst);
                self.state.changed.notify_waiters();
                json("200 OK", serde_json::json!({"environment_id": ENVIRONMENT}))
            }
            ("DELETE", "/api/environment") => json("200 OK", serde_json::json!({})),
            ("POST", "/api/events") => {
                let batch: EventBatch = serde_json::from_value(body).unwrap();
                let mut completed = self.state.completed.lock().unwrap();
                let mut events = self.state.events.lock().unwrap();
                for envelope in batch.events {
                    events.push(envelope.event.clone());
                    if let ControlEvent::Session {
                        session_id,
                        event: sven_vocab::SessionEvent::TurnComplete,
                        ..
                    } = envelope.event
                    {
                        completed.insert(session_id);
                    }
                }
                drop((completed, events));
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
                self.model_answer(&body)
            }
            ("POST", "/api/chat/messages") if cookie.starts_with("session=") => {
                self.chat_message(&cookie, &body)
            }
            ("GET", chat)
                if chat.starts_with("/api/chat/conversations/")
                    && cookie.starts_with("session=") =>
            {
                let conversation = chat.trim_start_matches("/api/chat/conversations/");
                json("200 OK", self.conversation_read(conversation))
            }
            ("POST" | "GET", chat) if chat.starts_with("/api/chat/") => {
                json("401 Unauthorized", serde_json::json!({"error": "sign in"}))
            }
            _ => json("404 Not Found", serde_json::json!({})),
        };
        let _ = write.write_all(reply.as_bytes()).await;
    }

    /// The model API's answer to `request`: the first rule that fits, else
    /// a short text.
    fn model_answer(&self, request: &serde_json::Value) -> String {
        let messages = request["messages"].as_array().cloned().unwrap_or_default();
        let last_user = messages.iter().rposition(|m| m["role"] == "user");
        let said = last_user.map_or_else(String::new, |at| messages[at]["content"].to_string());
        let answered_by_a_tool =
            last_user.is_some_and(|at| messages[at + 1..].iter().any(|m| m["role"] == "tool"));
        let reply = self
            .state
            .model_rules
            .lock()
            .unwrap()
            .iter()
            .find(|(when, reply)| {
                said.contains(when.as_str())
                    && !(answered_by_a_tool && matches!(reply, ModelReply::ToolCall { .. }))
            })
            .map(|(_, reply)| reply.clone())
            .unwrap_or_else(|| ModelReply::Text("Hello from the scripted model.".into()));
        let chunk = |delta: serde_json::Value, finish: Option<&str>| {
            serde_json::json!({"id": "c", "object": "chat.completion.chunk",
                "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
        };
        let mut frames = String::new();
        let finish = match reply {
            ModelReply::Text(text) => {
                for word in text.split_inclusive(' ') {
                    frames.push_str(&format!(
                        "data: {}\n\n",
                        chunk(serde_json::json!({"content": word}), None)
                    ));
                }
                "stop"
            }
            ModelReply::ToolCall {
                id,
                name,
                arguments,
            } => {
                let call = serde_json::json!({"tool_calls": [{"index": 0, "id": id, "type": "function",
                    "function": {"name": name, "arguments": arguments.to_string()}}]});
                frames.push_str(&format!("data: {}\n\n", chunk(call, None)));
                "tool_calls"
            }
        };
        let mut last = chunk(serde_json::json!({}), Some(finish));
        last["usage"] =
            serde_json::json!({"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15});
        frames.push_str(&format!("data: {last}\n\ndata: [DONE]\n\n"));
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{frames}"
        )
    }

    /// Takes a person's message: a `started` frame naming the answer and,
    /// unless streams are cut, its `done`.
    fn chat_message(&self, cookie: &str, body: &serde_json::Value) -> String {
        let conversation_id = body["conversationId"].as_str().unwrap_or_default();
        let mut messages = self.state.chat_messages.lock().unwrap();
        messages.push(ChatMessage {
            cookie: cookie.to_string(),
            conversation_id: conversation_id.to_string(),
            text: body["text"].as_str().unwrap_or_default().to_string(),
        });
        let message_id = format!("m-{}", messages.len());
        drop(messages);
        let cut = self.state.cut_chat_streams.load(Ordering::SeqCst);
        self.state
            .streaming
            .lock()
            .unwrap()
            .insert(message_id.clone(), usize::from(cut));
        let started =
            serde_json::json!({"conversationId": conversation_id, "messageId": message_id});
        let mut frames = format!("event: started\ndata: {started}\n\n");
        if !cut {
            frames.push_str("event: done\ndata: {}\n\n");
        }
        self.state.changed.notify_waiters();
        format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{frames}"
        )
    }

    /// The conversation's messages, each answered with [`CHAT_ANSWER`] once
    /// it is no longer being written.
    fn conversation_read(&self, conversation: &str) -> serde_json::Value {
        let sent = self.state.chat_messages.lock().unwrap().clone();
        let mut streaming = self.state.streaming.lock().unwrap();
        let messages: Vec<serde_json::Value> = sent
            .iter()
            .enumerate()
            .filter(|(_, message)| message.conversation_id == conversation)
            .map(|(n, _)| {
                let id = format!("m-{}", n + 1);
                let waiting = streaming.get_mut(&id);
                let still_writing = waiting.is_some_and(|reads| {
                    let more = *reads > 0;
                    *reads = reads.saturating_sub(1);
                    more
                });
                serde_json::json!({
                    "id": id,
                    "state": if still_writing { "STREAMING" } else { "DONE" },
                    "parts": [{"type": "text", "text": CHAT_ANSWER}],
                })
            })
            .collect();
        serde_json::json!({"messages": messages})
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

/// One call a scripted MCP server answered.
#[derive(Debug, Clone, PartialEq)]
pub struct McpCall {
    pub tool: String,
    pub arguments: serde_json::Value,
}

/// A scripted MCP server over Streamable HTTP on loopback: iris' two
/// knowledge tools, answered the same way every time, for whoever presents
/// its key as a bearer token. It keeps the calls it answered.
pub struct McpServer {
    /// The endpoint, as a client's configuration names it.
    pub url: String,
    calls: Arc<Mutex<Vec<McpCall>>>,
}

impl McpServer {
    pub async fn start(key: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Self {
            url: format!("http://{}/api/mcp", listener.local_addr().unwrap()),
            calls: Arc::default(),
        };
        let (key, calls) = (key.to_string(), Arc::clone(&server.calls));
        tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (key, calls) = (key.clone(), Arc::clone(&calls));
                tokio::spawn(async move { mcp_exchange(stream, &key, &calls).await });
            }
        });
        server
    }

    /// Every tool call answered, in the order they arrived.
    pub fn calls(&self) -> Vec<McpCall> {
        self.calls.lock().unwrap().clone()
    }
}

async fn mcp_exchange(stream: tokio::net::TcpStream, key: &str, calls: &Mutex<Vec<McpCall>>) {
    let (read, mut write) = stream.into_split();
    let mut reader = BufReader::new(read);
    let mut line = String::new();
    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
        return;
    }
    let method = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let (mut length, mut bearer) = (0usize, String::new());
    loop {
        line.clear();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.trim().split_once(": ") {
            if k.eq_ignore_ascii_case("content-length") {
                length = v.parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                bearer = v.trim_start_matches("Bearer ").to_string();
            }
        }
    }
    let mut body = vec![0u8; length];
    let _ = reader.read_exact(&mut body).await;
    let empty = |status: &str| {
        format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
    };
    let reply = if bearer != key {
        empty("401 Unauthorized")
    } else if method != "POST" {
        // No server-initiated stream, no session to end.
        empty(if method == "DELETE" {
            "200 OK"
        } else {
            "405 Method Not Allowed"
        })
    } else {
        let request: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        match request.get("id") {
            // A notification is accepted and not answered.
            None => empty("202 Accepted"),
            Some(id) => {
                let result = mcp_result(&request, calls);
                let text =
                    serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
                format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                    text.len()
                )
            }
        }
    };
    let _ = write.write_all(reply.as_bytes()).await;
}

fn mcp_result(request: &serde_json::Value, calls: &Mutex<Vec<McpCall>>) -> serde_json::Value {
    match request["method"].as_str().unwrap_or_default() {
        "initialize" => serde_json::json!({
            "protocolVersion": request["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "scripted-iris", "version": "1"},
        }),
        "tools/list" => {
            let tools: Vec<serde_json::Value> = ["knowledge_search", "knowledge_context"]
                .iter()
                .map(|name| {
                    serde_json::json!({
                        "name": name,
                        "description": format!("The scripted {name}."),
                        "inputSchema": {"type": "object", "properties": {}},
                    })
                })
                .collect();
            serde_json::json!({ "tools": tools })
        }
        "tools/call" => {
            let tool = request["params"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let arguments = request["params"]["arguments"].clone();
            calls.lock().unwrap().push(McpCall {
                tool: tool.clone(),
                arguments,
            });
            serde_json::json!({"content": [{"type": "text", "text": format!("{tool}: 3 items")}]})
        }
        _ => serde_json::json!({}),
    }
}
