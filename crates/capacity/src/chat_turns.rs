// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! WK-006's turns against a live server: each is a message a person sends a
//! hosted agent through the server's own chat interface, as its web
//! application does (`POST /api/chat/messages`, signed in with the person's
//! session), in the person's conversation that runs on their hosted
//! environment. The
//! server queues the turn on the host's command stream; the host this tool
//! runs answers it with the server's model API.
//!
//! What the tool needs of each instance is one JSON file in the conversations
//! directory, named as its sign-in file (`i-00000.yaml` and `i-00000.json`):
//!
//! ```json
//! {"chat_url": "http://127.0.0.1:3000/api/chat/messages",
//!  "conversation_id": "<uuid>", "model": "<model>", "cookie": "<session cookie>"}
//! ```
//!
//! An isolated test deployment's capacity driver writes them; `chat_url` must
//! be on the server the run loads, and the cookie is never printed. A turn is
//! `completed` when the server says its answer is done, and its artifact is
//! the answer's text as the server keeps it (`answer.txt` in the turn's own
//! directory); `failed` with the server's words otherwise.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::turns::{HostedTurns, InstanceRef, TurnOutcome};

/// How one instance's person sends a message.
#[derive(Deserialize)]
struct Conversation {
    chat_url: String,
    conversation_id: String,
    model: String,
    cookie: String,
}

/// The longest wait between two reads of an answer the stream stopped
/// following (the server ends a stream after a while; the answer goes on).
const POLL_EVERY: Duration = Duration::from_millis(500);

/// WK-006's turns through the server's chat interface.
pub struct ChatTurns {
    prompt: String,
    /// The server's origin, which every request goes to.
    origin: String,
    conversations: HashMap<String, Conversation>,
    /// Where each turn's answer is kept: `<answers>/<turn id>/answer.txt`.
    answers: PathBuf,
    client: reqwest::Client,
}

impl ChatTurns {
    /// Reads every conversation file (`*.json`) of `dir`.
    ///
    /// # Errors
    ///
    /// The directory cannot be read, or a file is malformed or names a chat
    /// URL that is not on `server`.
    pub fn load(
        dir: &Path,
        server: &str,
        prompt: String,
        answers: PathBuf,
    ) -> Result<Self, String> {
        let origin = origin_of(server)?;
        let mut conversations = HashMap::new();
        let entries = std::fs::read_dir(dir)
            .map_err(|e| format!("the conversations directory {}: {e}", dir.display()))?;
        for path in entries.flatten().map(|entry| entry.path()) {
            if !path.is_file() || path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let shown = path.display();
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("the conversation file {shown}: {e}"))?;
            let conversation: Conversation = serde_json::from_str(&text)
                .map_err(|e| format!("the conversation file {shown}: {e}"))?;
            if origin_of(&conversation.chat_url)? != origin {
                return Err(format!(
                    "the conversation file {shown} names a chat URL that is not on {origin}"
                ));
            }
            let login = path
                .file_stem()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
            conversations.insert(login, conversation);
        }
        sven_http::ensure_crypto_provider();
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("the HTTP client: {e}"))?;
        Ok(Self {
            prompt,
            origin,
            conversations,
            answers,
            client,
        })
    }

    async fn turn(&self, conversation: &Conversation, turn_id: &str) -> Result<String, String> {
        let request_id = uuid::Uuid::new_v4().to_string();
        let mut response = self
            .client
            .post(&conversation.chat_url)
            .header("cookie", &conversation.cookie)
            .header("sec-fetch-site", "same-origin")
            .header("accept", "text/event-stream")
            .json(&serde_json::json!({
                "text": self.prompt,
                "conversationId": conversation.conversation_id,
                "model": conversation.model,
                "requestId": request_id,
            }))
            .send()
            .await
            .map_err(|e| format!("sending the message: {e}"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(format!("HTTP {}: {}", status.as_u16(), clip(&body)));
        }
        let mut frames = Frames::default();
        let mut started: Option<(String, String)> = None;
        loop {
            let chunk = match response.chunk().await {
                Ok(Some(chunk)) => chunk,
                // The stream ended without the answer's end: read it below.
                Ok(None) | Err(_) => break,
            };
            for (event, data) in frames.push(&chunk) {
                match event.as_str() {
                    "started" => started = ids_of(&data),
                    "done" => {
                        let (conversation_id, message_id) = started
                            .clone()
                            .ok_or("the answer ended before it said where it was")?;
                        return self
                            .answer(conversation, &conversation_id, &message_id, turn_id)
                            .await;
                    }
                    "error" => return Err(format!("the answer failed: {}", clip(&data))),
                    _ => {}
                }
            }
        }
        let (conversation_id, message_id) =
            started.ok_or("the server answered no started frame")?;
        self.answer(conversation, &conversation_id, &message_id, turn_id)
            .await
    }

    /// Reads the answer until the server says it is no longer being written,
    /// and keeps its text as the turn's artifact.
    async fn answer(
        &self,
        conversation: &Conversation,
        conversation_id: &str,
        message_id: &str,
        turn_id: &str,
    ) -> Result<String, String> {
        let url = format!("{}/api/chat/conversations/{conversation_id}", self.origin);
        loop {
            let read: ConversationRead = self
                .client
                .get(&url)
                .header("cookie", &conversation.cookie)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| format!("reading the answer: {e}"))?
                .json()
                .await
                .map_err(|e| format!("reading the answer: {e}"))?;
            let message = read
                .messages
                .into_iter()
                .find(|message| message.id == message_id)
                .ok_or("the answer is not in its conversation")?;
            match message.state.as_str() {
                "STREAMING" => tokio::time::sleep(POLL_EVERY).await,
                "FAILED" => return Err(format!("the answer failed: {}", message.text())),
                _ => {
                    let dir = self.answers.join(turn_id);
                    std::fs::create_dir_all(&dir)
                        .and_then(|()| std::fs::write(dir.join("answer.txt"), message.text()))
                        .map_err(|e| format!("keeping the answer: {e}"))?;
                    return Ok(dir.display().to_string());
                }
            }
        }
    }
}

#[async_trait]
impl HostedTurns for ChatTurns {
    async fn run_turn(&self, instance: &InstanceRef, turn_id: &str) -> TurnOutcome {
        let Some(conversation) = self.conversations.get(&instance.login) else {
            return TurnOutcome::failed("the instance has no conversation file", None, None);
        };
        match self.turn(conversation, turn_id).await {
            Ok(dir) => TurnOutcome::completed(0, Some(PathBuf::from(dir))),
            Err(reason) => TurnOutcome::failed(reason, None, None),
        }
    }
}

#[derive(Deserialize)]
struct ConversationRead {
    messages: Vec<MessageRead>,
}

#[derive(Deserialize)]
struct MessageRead {
    id: String,
    state: String,
    #[serde(default)]
    parts: Vec<serde_json::Value>,
}

impl MessageRead {
    /// The text of its text parts, in order.
    fn text(&self) -> String {
        self.parts
            .iter()
            .filter(|part| part.get("type").and_then(|t| t.as_str()) == Some("text"))
            .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
            .collect()
    }
}

/// Server-sent events split into `(event, data)` as their frames complete.
#[derive(Default)]
struct Frames {
    pending: String,
}

impl Frames {
    fn push(&mut self, bytes: &[u8]) -> Vec<(String, String)> {
        self.pending.push_str(&String::from_utf8_lossy(bytes));
        let mut frames = Vec::new();
        while let Some(end) = self.pending.find("\n\n") {
            let frame: String = self.pending.drain(..end + 2).collect();
            let mut event = String::from("message");
            let mut data = String::new();
            for line in frame.lines() {
                if let Some(value) = line.strip_prefix("event:") {
                    event = value.trim().to_string();
                } else if let Some(value) = line.strip_prefix("data:") {
                    data.push_str(value.trim_start());
                }
            }
            frames.push((event, data));
        }
        frames
    }
}

/// The conversation and the answer a `started` frame names.
fn ids_of(data: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(data).ok()?;
    Some((
        value.get("conversationId")?.as_str()?.to_string(),
        value.get("messageId")?.as_str()?.to_string(),
    ))
}

fn origin_of(url: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("{url}: {e}"))?;
    Ok(parsed.origin().ascii_serialization())
}

/// A server's words, bounded for a report.
fn clip(text: &str) -> String {
    text.chars().take(1000).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_read_across_chunks() {
        let mut frames = Frames::default();
        assert!(frames
            .push(b"event: started\ndata: {\"conversationId\":\"c\",")
            .is_empty());
        let read = frames.push(b"\"messageId\":\"m\"}\n\nevent: done\ndata: {}\n\n");
        assert_eq!(read.len(), 2);
        assert_eq!(ids_of(&read[0].1), Some(("c".into(), "m".into())));
        assert_eq!(read[1].0, "done");
    }
}
