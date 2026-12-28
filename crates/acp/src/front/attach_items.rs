// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in agent runtimes connected to a service then you can procure
// our services by sending an email to info@swedishembedded.com.
//! What a client of the host front can attach from the signed-in server
//! (SL-SPEC-012 ATT-6): the same two reads the terminal's picker makes
//! (`sven_remote::attach_items`), for an editor whose input lists them.
//!
//! * [`super::ATTACH_CHOICES_METHOD`] `{q}`: `{choices: [{group, title,
//!   detail, reference}], knowledgeAway}`;
//! * [`super::ATTACH_CONTENT_METHOD`] `{reference}`: `{name, data}`, the
//!   item's bytes in base64, read when the client sends its message.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use agent_client_protocol::Error;
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Value};
use sven_remote::attach_items::AttachClient;

use super::agent::Shared;

/// The client of the signed-in server, made once; none without a sign-in.
fn client(shared: &Rc<RefCell<Shared>>) -> Result<Arc<AttachClient>, Error> {
    if let Some(client) = shared.borrow().attach.clone() {
        return Ok(client);
    }
    let client = Arc::new(AttachClient::signed_in().ok_or_else(|| {
        Error::auth_required().data("sign in (sven auth login) to attach items of the server")
    })?);
    shared.borrow_mut().attach = Some(Arc::clone(&client));
    Ok(client)
}

/// Answers `method` when it is one of these; none otherwise.
pub(crate) async fn handle(
    method: &str,
    params: &str,
    shared: &Rc<RefCell<Shared>>,
) -> Option<Result<Value, Error>> {
    match method {
        super::ATTACH_CHOICES_METHOD => Some(choices(params, shared).await),
        super::ATTACH_CONTENT_METHOD => Some(content(params, shared).await),
        _ => None,
    }
}

async fn choices(params: &str, shared: &Rc<RefCell<Shared>>) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Params {
        #[serde(default)]
        q: String,
    }
    let params: Params =
        serde_json::from_str(params).map_err(|e| Error::invalid_params().data(e.to_string()))?;
    let client = client(shared)?;
    let (choices, knowledge_away) = client
        .choices(&params.q)
        .await
        .map_err(|why| Error::internal_error().data(why))?;
    let choices: Vec<Value> = choices
        .into_iter()
        .map(|c| json!({ "group": c.group, "title": c.title, "detail": c.detail, "reference": c.reference }))
        .collect();
    Ok(json!({ "choices": choices, "knowledgeAway": knowledge_away }))
}

async fn content(params: &str, shared: &Rc<RefCell<Shared>>) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Params {
        reference: String,
    }
    let params: Params =
        serde_json::from_str(params).map_err(|e| Error::invalid_params().data(e.to_string()))?;
    let client = client(shared)?;
    let (name, bytes) = client
        .content(&params.reference)
        .await
        .map_err(|why| Error::internal_error().data(why))?;
    Ok(json!({ "name": name, "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
}
