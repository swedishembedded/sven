// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting AI agents to
// third-party tool servers for its clients. If your team needs expertise in
// MCP integrations then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The answer an MCP server gives to a JSON-RPC request over plain HTTP, for
//! the loopback servers of these tests.

use serde_json::{json, Value};
use sven_test_support::http::{Request, Response};

/// A request's JSON-RPC body; `null` when it was not JSON.
pub fn rpc_body(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap_or_default()
}

/// The answer to `request`: with an id and an `outcome` (`"result"` or
/// `"error"` and its value) the JSON-RPC response, otherwise a bare 202, as
/// for a notification.
pub fn rpc_reply(request: &Value, outcome: Option<(&str, Value)>) -> Response {
    match (request.get("id"), outcome) {
        (Some(id), Some((key, value))) => {
            let mut body = json!({ "jsonrpc": "2.0", "id": id });
            body[key] = value;
            Response::json(200, body)
        }
        _ => Response::new(202),
    }
}
