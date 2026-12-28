// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A conversation's history, replayed to a client that loads it: read from
//! the server's journal (`sven_remote::journal_follow`, the record every
//! surface shows), told as ACP updates, and handed whole to a client that
//! renders sven's messages itself.

use agent_client_protocol::{
    ContentBlock, ContentChunk, SessionNotification, SessionUpdate, ToolCall, ToolCallStatus,
};
use serde_json::Value;
use sven_remote::journal_follow::{Follower, ShownMessage};
use sven_remote::HostLink;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

use super::{ext, ToClient, HISTORY_METHOD};

/// Tells the client conversation `session` as it stands at the server.
///
/// # Errors
///
/// The server cannot be asked, or its answer is not a conversation.
pub(crate) async fn replay(
    link: &HostLink,
    session: Uuid,
    to_client: &UnboundedSender<ToClient>,
) -> anyhow::Result<()> {
    let mut follower = Follower::new(session);
    follower.catch_up(link.server()).await?;
    let messages = follower.shown();
    // A client that draws sven's messages itself gets them whole, as the
    // server's interface does: each with its id, role, state and parts (and
    // an author, which the journal does not name per message).
    let whole: Vec<Value> = messages
        .iter()
        .map(|m| serde_json::json!({ "id": m.id, "role": m.role, "author": "", "state": m.state, "parts": m.parts }))
        .collect();
    let _ = to_client.send(ToClient::Ext(ext(
        HISTORY_METHOD,
        &serde_json::json!({ "sessionId": session, "messages": whole }),
    )));
    for message in &messages {
        for update in updates_of(message) {
            let _ = to_client.send(ToClient::Update(SessionNotification::new(
                session.to_string(),
                update,
            )));
        }
    }
    Ok(())
}

/// The ACP updates that tell `message`.
pub(crate) fn updates_of(message: &ShownMessage) -> Vec<SessionUpdate> {
    let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(&message.parts) else {
        return Vec::new();
    };
    let user = message.role == "user";
    parts
        .iter()
        .filter_map(|part| {
            let field = |name: &str| part.get(name).and_then(Value::as_str);
            match field("type")? {
                "text" => {
                    let chunk = ContentChunk::new(ContentBlock::from(field("text")?));
                    Some(if user {
                        SessionUpdate::UserMessageChunk(chunk)
                    } else {
                        SessionUpdate::AgentMessageChunk(chunk)
                    })
                }
                "reasoning" => Some(SessionUpdate::AgentThoughtChunk(ContentChunk::new(
                    ContentBlock::from(field("text")?),
                ))),
                "tool_call" => {
                    let id = field("id").or_else(|| field("callId"))?;
                    let name = field("name").unwrap_or("tool");
                    let mut call = ToolCall::new(id.to_string(), name.to_string())
                        .status(ToolCallStatus::Completed);
                    if let Some(args) = part
                        .get("arguments")
                        .or_else(|| part.get("args"))
                        .or_else(|| part.get("input"))
                    {
                        call = call.raw_input(args.clone());
                    }
                    Some(SessionUpdate::ToolCall(call))
                }
                _ => None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(role: &str, parts: Value) -> ShownMessage {
        ShownMessage {
            id: "m".into(),
            role: role.into(),
            state: "complete".into(),
            parts: parts.to_string(),
        }
    }

    #[test]
    fn a_persons_and_the_agents_messages_are_told_as_theirs() {
        let user = updates_of(&message(
            "user",
            serde_json::json!([{"type": "text", "text": "fix it"}]),
        ));
        assert!(matches!(&user[..], [SessionUpdate::UserMessageChunk(_)]));

        let agent = updates_of(&message(
            "assistant",
            serde_json::json!([
                {"type": "reasoning", "text": "thinking"},
                {"type": "tool_call", "id": "c1", "name": "read_file", "args": {"path": "a"}},
                {"type": "text", "text": "done"},
                {"type": "approval", "callId": "c1"}
            ]),
        ));
        assert!(matches!(
            &agent[..],
            [
                SessionUpdate::AgentThoughtChunk(_),
                SessionUpdate::ToolCall(_),
                SessionUpdate::AgentMessageChunk(_)
            ]
        ));
    }

    #[test]
    fn parts_that_are_not_json_tell_nothing() {
        assert!(updates_of(&message("user", Value::Null)).is_empty());
        let broken = ShownMessage {
            parts: "not json".into(),
            ..message("user", Value::Null)
        };
        assert!(updates_of(&broken).is_empty());
    }
}
