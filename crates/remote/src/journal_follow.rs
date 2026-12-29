// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for showing every surface the
// same live record of agent work, for its clients. If your team needs
// expertise in event-driven agent records then you can procure our services
// by sending an email to info@swedishembedded.com.
//! A conversation the server keeps, followed from its journal: the one
//! record of what was said and done (SL-SPEC-004 D-25, DOC-1). Its entries,
//! and the pieces of an answer being written, are folded by the interaction
//! model every surface uses; a stored text the entries name by digest is
//! read from the server and put back, so the words show. What the model
//! holds is given as [`ShownMessage`]s, the form the terminal's attached
//! conversation (`attach.rs`), `sven rc show` and the host front's history
//! take.
//!
//! The follower only reads: what a person adds goes through the server,
//! which records it in the journal and so here.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};
use sven_interaction::snapshot::{MessageState, Part, ToolStatus};
use sven_interaction::{Frame, Model, Snapshot, Source};
use sven_journal::{Entry, RawEntry, Role};
use sven_vocab::reply::read_arguments;
use uuid::Uuid;

use crate::client::{JournalEvent, RemoteClient};

/// The longest stored text put back for showing; a longer one stays a note
/// of its size.
pub const MAX_SHOWN_PAYLOAD: u64 = 256 * 1024;

/// One message as it is shown: its id, role (`user`, `assistant`), state
/// (`streaming`, `complete`, `failed` for one stopped before it ended) and
/// parts, a JSON array of objects
/// with a `type`: `text` and `reasoning` (`text`), `tool_call` (`callId`,
/// `name`, `arguments`), `tool_result` (`callId`, `result`, `isError`),
/// `approval` (`callId`, `name`, `status`: `pending` or `decided`) and
/// `error` (`message`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShownMessage {
    pub id: String,
    pub role: String,
    pub state: String,
    pub parts: String,
}

/// One conversation's journal, as far as it was read, folded.
pub struct Follower {
    conversation: Uuid,
    model: Model,
    /// The number of the last entry taken.
    seq: u64,
    /// The stored texts read so far, by digest.
    texts: HashMap<String, String>,
    /// Every call that ever waited for approval, so one decided shows as
    /// decided.
    asked: HashSet<String>,
}

impl Follower {
    /// A follower of `conversation` that has read nothing yet.
    #[must_use]
    pub fn new(conversation: Uuid) -> Self {
        Self {
            conversation,
            model: Model::main(Source::Record),
            seq: 0,
            texts: HashMap::new(),
            asked: HashSet::new(),
        }
    }

    /// The number of the last entry taken: where a stream resumes.
    #[must_use]
    pub fn after(&self) -> u64 {
        self.seq
    }

    /// What the model holds now.
    #[must_use]
    pub fn snapshot(&self) -> &Snapshot {
        self.model.snapshot()
    }

    /// Reads every entry after the last one taken.
    ///
    /// # Errors
    ///
    /// The server cannot be asked, or its journal has a hole.
    pub async fn catch_up(&mut self, client: &RemoteClient) -> anyhow::Result<()> {
        loop {
            let page = client.person_journal(self.conversation, self.seq).await?;
            let before = self.seq;
            self.take_entries(client, page.entries).await?;
            if self.seq == before || self.seq >= page.head {
                return Ok(());
            }
        }
    }

    /// Takes one event of the journal stream.
    ///
    /// # Errors
    ///
    /// The journal has a hole, or a stored text cannot be asked for.
    pub async fn take(&mut self, client: &RemoteClient, event: JournalEvent) -> anyhow::Result<()> {
        match event {
            JournalEvent::Entry(raw) => self.take_entries(client, vec![raw]).await,
            JournalEvent::Frame(frame) => {
                self.take_frames(&[frame]);
                Ok(())
            }
        }
    }

    /// Takes pieces of an answer being written.
    pub fn take_frames(&mut self, frames: &[Frame]) {
        self.model.apply_frames(frames);
        self.note_asked();
    }

    async fn take_entries(
        &mut self,
        client: &RemoteClient,
        raws: Vec<RawEntry>,
    ) -> anyhow::Result<()> {
        let mut entries = Vec::new();
        for raw in raws {
            // One taken before (a stream that resumed) changes nothing.
            if raw.seq <= self.seq {
                continue;
            }
            anyhow::ensure!(
                raw.seq == self.seq + 1,
                "the server's journal of {} has a hole before entry {}",
                self.conversation,
                raw.seq
            );
            let mut body = raw.typed_body();
            for digest in body.payloads() {
                if self.texts.contains_key(digest) {
                    continue;
                }
                if let Some(bytes) = client.person_payload(self.conversation, digest).await? {
                    self.texts.insert(
                        digest.to_string(),
                        String::from_utf8_lossy(&bytes).into_owned(),
                    );
                }
            }
            let texts = &self.texts;
            body.inline_stored(|digest, bytes| {
                (bytes <= MAX_SHOWN_PAYLOAD)
                    .then(|| texts.get(digest).cloned())
                    .flatten()
            });
            self.seq = raw.seq;
            entries.push(Entry {
                body,
                conversation: raw.conversation,
                thread: raw.thread,
                seq: raw.seq,
                writer: raw.writer,
                at_ms: raw.at_ms,
                answer_id: raw.answer_id,
            });
        }
        self.model.apply_entries(&entries);
        self.note_asked();
        Ok(())
    }

    fn note_asked(&mut self) {
        for attention in &self.model.snapshot().attention {
            if let sven_interaction::snapshot::Attention::Approval { call_id, .. } = attention {
                self.asked.insert(call_id.clone());
            }
        }
    }

    /// The messages the model holds, as they are shown.
    #[must_use]
    pub fn shown(&self) -> Vec<ShownMessage> {
        shown(self.model.snapshot(), &self.asked)
    }
}

/// `snapshot`'s messages as they are shown; `asked`: every call that ever
/// waited for approval.
fn shown(snapshot: &Snapshot, asked: &HashSet<String>) -> Vec<ShownMessage> {
    let waiting: HashSet<&str> = snapshot
        .attention
        .iter()
        .filter_map(|a| match a {
            sven_interaction::snapshot::Attention::Approval { call_id, .. } => {
                Some(call_id.as_str())
            }
            _ => None,
        })
        .collect();
    snapshot
        .messages
        .iter()
        .filter(|m| matches!(m.role, Role::User | Role::Assistant))
        .map(|m| {
            let mut parts = Vec::new();
            for part in &m.parts {
                match part {
                    Part::Text { text, .. } => parts.push(json!({ "type": "text", "text": text })),
                    Part::Reasoning { text, .. } => parts.push(json!({ "type": "reasoning", "text": text })),
                    Part::Tool(call) => {
                        let arguments = read_arguments(&call.arguments).unwrap_or_else(|_| Value::String(call.arguments.clone()));
                        parts.push(json!({ "type": "tool_call", "callId": call.call_id, "name": call.tool, "arguments": arguments }));
                        if asked.contains(&call.call_id) {
                            let status = if waiting.contains(call.call_id.as_str()) { "pending" } else { "decided" };
                            parts.push(json!({ "type": "approval", "callId": call.call_id, "name": call.tool, "arguments": arguments, "status": status }));
                        }
                        if call.status != ToolStatus::Running {
                            parts.push(json!({
                                "type": "tool_result",
                                "callId": call.call_id,
                                "result": call.output.clone().unwrap_or_default(),
                                "isError": call.status == ToolStatus::Failed,
                            }));
                        }
                    }
                    Part::Error { text, .. } => parts.push(json!({ "type": "error", "message": text })),
                    _ => {}
                }
            }
            ShownMessage {
                id: m.key.clone(),
                role: if m.role == Role::User { "user" } else { "assistant" }.to_string(),
                state: match m.state {
                    MessageState::Streaming => "streaming",
                    MessageState::Complete => "complete",
                    // A stopped answer reads as the failed one every reader of
                    // conversations knows.
                    MessageState::Stopped => "failed",
                }
                .to_string(),
                parts: Value::Array(parts).to_string(),
            }
        })
        .collect()
}

/// A server for tests that keeps one conversation's journal and answers the
/// reads of it, its stream (the entries after the one asked, then the end)
/// and what a client sends: messages (`202`), decisions on calls (`204`),
/// and a file's upload as the server declares it (`201`, naming
/// [`over_http::UPLOADED`]), put in its store (which refuses a request
/// carrying the machine's key) and completed. Each request a client sends is
/// recorded as `"<method> <path> <body>"`, in order. The key is `k`.
#[cfg(test)]
pub(crate) mod over_http {
    use std::sync::{Arc, Mutex};

    use sven_journal::{Body, RawEntry, Writer};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    /// The file id the server gives the one file uploaded to it.
    pub(crate) const UPLOADED: &str = "00000000-0000-4000-8000-000000000001";

    /// The journal the server keeps, which a test adds entries to.
    #[derive(Clone, Default)]
    pub(crate) struct Journal(pub Arc<Mutex<Vec<RawEntry>>>);

    impl Journal {
        /// Records `body` as the next entry, in `answer` when given.
        pub(crate) fn add(&self, conversation: Uuid, answer: Option<&str>, body: Body) {
            let mut entries = self.0.lock().unwrap();
            let seq = entries.len() as u64 + 1;
            entries.push(RawEntry {
                conversation: conversation.to_string(),
                thread: "main".into(),
                seq,
                writer: Writer::host("h1"),
                at_ms: 1_766_000_000_000 + seq,
                answer_id: answer.map(str::to_string),
                body: serde_json::to_value(body).unwrap(),
            });
        }
    }

    /// Serves `journal` of conversation `id`; returns the control URL and
    /// what clients sent.
    pub(crate) async fn serve(id: Uuid, journal: Journal) -> (String, Arc<Mutex<Vec<String>>>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&sent);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = vec![0u8; 1 << 20];
                let mut read = 0;
                loop {
                    match socket.read(&mut request[read..]).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => read += n,
                    }
                    let text = String::from_utf8_lossy(&request[..read]).to_string();
                    let Some((head, body)) = text.split_once("\r\n\r\n") else {
                        continue;
                    };
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|n| n.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&request[..read]).to_string();
                let method = request
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let target = request
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let authorized = request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer k\r\n");
                let body = request
                    .split_once("\r\n\r\n")
                    .map(|(_, b)| b)
                    .unwrap_or_default();
                let after: u64 = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("after="))
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let person = format!("/api/workspace/person/conversations/{id}/journal");
                let conversation = format!("/api/workspace/conversations/{id}");
                let record = || {
                    recorded
                        .lock()
                        .unwrap()
                        .push(format!("{method} {path} {body}"))
                };
                let json = |status: &str, body: String| {
                    format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len())
                };
                let entries: Vec<RawEntry> = journal
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|e| e.seq > after)
                    .cloned()
                    .collect();
                let head = journal.0.lock().unwrap().len();
                let response = if path == "/store/upload" {
                    if request.to_ascii_lowercase().contains("authorization:") {
                        "HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_string()
                    } else {
                        record();
                        "HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                            .to_string()
                    }
                } else if !authorized {
                    "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_string()
                } else if method == "GET" && path == person {
                    json(
                        "200 OK",
                        serde_json::json!({ "head": head, "entries": entries }).to_string(),
                    )
                } else if method == "GET" && path == format!("{person}/stream") {
                    let events: String = entries
                        .iter()
                        .map(|e| {
                            format!(
                                "event: entry\nid: {}\ndata: {}\n\n",
                                e.seq,
                                serde_json::to_string(e).unwrap()
                            )
                        })
                        .collect();
                    format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n{events}")
                } else if method == "POST" && path == format!("{conversation}/files") {
                    record();
                    json(
                        "201 Created",
                        serde_json::json!({
                            "file": {"uri": format!("mcp-file://files/{UPLOADED}")},
                            "upload": {"method": "PUT", "url": format!("http://{address}/store/upload"), "headers": {"content-type": "image/png"}},
                        })
                        .to_string(),
                    )
                } else if method == "POST"
                    && path == format!("{conversation}/files/{UPLOADED}/complete")
                {
                    record();
                    json("200 OK", "{\"file\":{}}".into())
                } else if method == "POST" && path == format!("{conversation}/messages") {
                    record();
                    json("202 Accepted", "{\"message_id\":\"m\"}".into())
                } else if path == format!("{conversation}/approvals") {
                    record();
                    "HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n".to_string()
                } else {
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{address}/api/workspace"), sent)
    }
}

#[cfg(test)]
mod tests {
    use sven_journal::{Body, Content, Role};
    use uuid::Uuid;

    use super::over_http::{serve, Journal};
    use super::Follower;
    use crate::client::RemoteClient;

    #[tokio::test]
    async fn the_journal_is_folded_into_the_messages_shown_and_a_resumed_read_takes_nothing_twice()
    {
        let id = Uuid::new_v4();
        let journal = Journal::default();
        journal.add(id, Some("a1"), Body::message(Role::User, "list files"));
        journal.add(
            id,
            Some("a1"),
            Body::ToolCall {
                call_id: "c1".into(),
                tool: "list_dir".into(),
                arguments: Content::text("{\"path\":\".\"}"),
            },
        );
        let (control, _) = serve(id, journal.clone()).await;
        let client = RemoteClient::new(&control, "k").unwrap();
        let mut follower = Follower::new(id);
        follower.catch_up(&client).await.unwrap();
        assert_eq!(follower.after(), 2);
        journal.add(id, Some("a1"), Body::message(Role::Assistant, "One file."));
        follower.catch_up(&client).await.unwrap();
        follower.catch_up(&client).await.unwrap();
        let shown = follower.shown();
        let texts: Vec<(String, String)> = shown
            .iter()
            .map(|m| (m.role.clone(), m.parts.clone()))
            .collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert_eq!(texts[0].0, "user");
        assert!(texts[0].1.contains("list files"));
        assert!(
            texts[1].1.contains("\"tool_call\"") && texts[1].1.contains("One file."),
            "{texts:?}"
        );
    }
}
