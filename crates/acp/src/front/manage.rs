// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a person does to a conversation besides writing to it, through the
//! host front, done by the host's server as from its own interface:
//!
//! * `sven/conversation/update` `{sessionId, title?, autoApprove?}`
//! * `sven/conversation/delete` `{sessionId}`
//! * `sven/conversation/archive` and `sven/conversation/unarchive`
//!   `{sessionId}`: out of the default list and kept, and back in it
//! * `sven/conversation/regenerate` `{sessionId}` answers `{answerId}`
//! * `sven/conversation/edit` `{sessionId, messageId, text}` answers
//!   `{answerId}`: the person's message (by its id in the conversation's
//!   history) is replaced and answered again
//! * `sven/conversation/cost` `{sessionId}` answers `{chargedMicroUsd}` (a
//!   decimal string)
//! * `sven/files/read` `{sessionId, fileId}` answers `{mediaType, data}`
//!   (base64), at most 25 MiB
//!
//! The turn a regenerate or edit starts reaches the client as its events;
//! its message is not echoed back, as for a prompt.

use std::cell::RefCell;
use std::rc::Rc;

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use sven_remote::HostLink;
use uuid::Uuid;

use super::agent::Shared;
use super::archive::{ARCHIVE_METHOD, UNARCHIVE_METHOD};
use super::{relay, ToClient};

pub const UPDATE_METHOD: &str = "sven/conversation/update";
pub const DELETE_METHOD: &str = "sven/conversation/delete";
pub const REGENERATE_METHOD: &str = "sven/conversation/regenerate";
pub const EDIT_METHOD: &str = "sven/conversation/edit";
pub const COST_METHOD: &str = "sven/conversation/cost";
pub const FILE_METHOD: &str = "sven/files/read";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Params {
    session_id: Uuid,
    title: Option<String>,
    auto_approve: Option<bool>,
    message_id: Option<String>,
    text: Option<String>,
    file_id: Option<String>,
}

/// Answers `method` when it is one of these; `None` for any other.
pub(crate) async fn handle(
    method: &str,
    params: &str,
    host: &HostLink,
    shared: &Rc<RefCell<Shared>>,
    to_client: &tokio::sync::mpsc::UnboundedSender<ToClient>,
) -> Option<anyhow::Result<Value>> {
    if ![
        UPDATE_METHOD,
        DELETE_METHOD,
        ARCHIVE_METHOD,
        UNARCHIVE_METHOD,
        REGENERATE_METHOD,
        EDIT_METHOD,
        COST_METHOD,
        FILE_METHOD,
    ]
    .contains(&method)
    {
        return None;
    }
    Some(answer(method, params, host, shared, to_client).await)
}

async fn answer(
    method: &str,
    params: &str,
    host: &HostLink,
    shared: &Rc<RefCell<Shared>>,
    to_client: &tokio::sync::mpsc::UnboundedSender<ToClient>,
) -> anyhow::Result<Value> {
    let p: Params = serde_json::from_str(params)?;
    let server = host.server();
    let id = p.session_id;
    match method {
        UPDATE_METHOD => {
            server
                .update_conversation(id, p.title.as_deref(), p.auto_approve)
                .await?;
            Ok(json!({}))
        }
        DELETE_METHOD => {
            server.delete_conversation(id).await?;
            Ok(json!({}))
        }
        ARCHIVE_METHOD | UNARCHIVE_METHOD => {
            server
                .archive_conversation(id, method == ARCHIVE_METHOD)
                .await?;
            Ok(json!({}))
        }
        REGENERATE_METHOD | EDIT_METHOD => {
            // Like a prompt: the turn's input is this client's own.
            shared.borrow_mut().watch.posting(id);
            let started = if method == REGENERATE_METHOD {
                server.regenerate(id).await
            } else {
                let message = p.message_id.unwrap_or_default();
                let text = p.text.unwrap_or_default();
                server.edit_message(id, &message, &text).await
            };
            let answer = started.as_ref().ok().map(ToString::to_string);
            let released = shared.borrow_mut().watch.posted(id, answer.as_deref());
            for out in released {
                relay(shared, to_client, out);
            }
            Ok(json!({ "answerId": started? }))
        }
        COST_METHOD => {
            let cost = server.conversation_cost(id).await?;
            Ok(json!({ "chargedMicroUsd": cost.to_string() }))
        }
        _ => {
            let file_id = p
                .file_id
                .filter(|f| {
                    !f.is_empty() && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                })
                .ok_or_else(|| anyhow::anyhow!("a file id is letters, digits and -"))?;
            let file = server.conversation_file(id, &file_id).await?;
            Ok(json!({
                "mediaType": file.media_type,
                "data": base64::engine::general_purpose::STANDARD.encode(file.bytes),
            }))
        }
    }
}
