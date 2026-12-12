// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for testing OAuth sign-ins to tool
// servers against stand-ins that count what they were asked, for its
// clients. If your team needs expertise in testing MCP sign-in flows then you
// can procure our services by sending an email to info@swedishembedded.com.
//! One loopback service playing an MCP server and its authorization server,
//! for the sign-in tests: it counts the clients registered and the
//! authorization requests it sees, and its MCP endpoint serves one tool to
//! the token it issued and answers 401 to every other.

use std::sync::{Arc, Mutex};

use serde_json::json;
use sven_test_support::http::{Response, Server};

use super::rpc::{rpc_body, rpc_reply};

/// The access token the service issues, and the only one its MCP endpoint
/// takes.
pub(super) const ACCESS_TOKEN: &str = "the-access-token";

/// What the authorization server saw.
#[derive(Default)]
pub(super) struct Seen {
    pub authorize_query: Option<String>,
    pub token_body: Option<String>,
    pub registrations: usize,
}

/// One server playing the MCP server's metadata and its authorization
/// server. Its authorize endpoint sends the browser back with `iss` set to
/// `iss_in_response` (its own issuer when `None`).
pub(super) fn authorization_server(
    iss_in_response: Option<String>,
    registration: bool,
) -> (Server, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let record = Arc::clone(&seen);
    let server = Server::start(move |request| {
        // The address the client used is the issuer it is told about.
        let base = format!("http://{}", request.header("host").unwrap_or_default());
        let iss = iss_in_response.clone();
        let (method, target, body) = (
            request.method.clone(),
            request.path.clone(),
            request.body_text(),
        );
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        if method == "POST"
            && path == "/mcp"
            && request.header("authorization") == Some(&format!("Bearer {ACCESS_TOKEN}"))
        {
            return mcp_answer(request);
        }
        let json = |v: serde_json::Value| (200, "application/json", v.to_string(), None);
        let response = match (method.as_str(), path) {
            ("GET", p) if p.starts_with("/.well-known/oauth-protected-resource") => {
                json(serde_json::json!({
                    "resource": format!("{base}/mcp"),
                    "authorization_servers": [base],
                }))
            }
            ("GET", p) if p.starts_with("/.well-known/oauth-authorization-server") => {
                let mut metadata = serde_json::json!({
                    "issuer": base,
                    "authorization_endpoint": format!("{base}/authorize"),
                    "token_endpoint": format!("{base}/token"),
                    "code_challenge_methods_supported": ["S256"],
                    "response_types_supported": ["code"],
                    "authorization_response_iss_parameter_supported": true,
                });
                if registration {
                    metadata["registration_endpoint"] = format!("{base}/register").into();
                }
                json(metadata)
            }
            ("POST", "/register") => {
                record.lock().unwrap().registrations += 1;
                (
                    201,
                    "application/json",
                    serde_json::json!({"client_id": "registered", "redirect_uris": []}).to_string(),
                    None,
                )
            }
            ("GET", "/authorize") => {
                record.lock().unwrap().authorize_query = Some(query.to_string());
                let param = |k: &str| {
                    url::form_urlencoded::parse(query.as_bytes())
                        .find(|(key, _)| key == k)
                        .map(|(_, v)| v.into_owned())
                        .unwrap()
                };
                let iss = iss.unwrap_or_else(|| base.clone());
                let location = format!(
                    "{}?code=the-code&state={}&iss={}",
                    param("redirect_uri"),
                    param("state"),
                    url::form_urlencoded::byte_serialize(iss.as_bytes()).collect::<String>()
                );
                (302, "text/plain", String::new(), Some(location))
            }
            ("POST", "/token") => {
                record.lock().unwrap().token_body = Some(body);
                json(serde_json::json!({
                    "access_token": ACCESS_TOKEN,
                    "token_type": "Bearer",
                    "expires_in": 3600,
                    "refresh_token": "the-refresh-token",
                }))
            }
            // The MCP endpoint refuses every token but the one it issued.
            ("POST", "/mcp") => (401, "text/plain", String::new(), Some(String::new())),
            _ => (404, "text/plain", String::new(), None),
        };
        reply(response)
    });
    (server, seen)
}

/// A 401 carries its challenge; anything else with a location redirects.
fn reply((status, kind, body, location): (u16, &str, String, Option<String>)) -> Response {
    let response = Response::new(status)
        .header("content-type", kind)
        .body(body);
    match location {
        Some(_) if status == 401 => response.header("www-authenticate", "Bearer"),
        Some(l) => response.header("location", l),
        None => response,
    }
}

/// The MCP endpoint for the token it issued: one tool, `ping`.
fn mcp_answer(http: &sven_test_support::http::Request) -> Response {
    let request = rpc_body(http);
    let outcome = match request["method"].as_str().unwrap_or_default() {
        "server/discover" => Some((
            "error",
            json!({ "code": -32601, "message": "method not found" }),
        )),
        "initialize" => Some((
            "result",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "stand-in", "version": "1" },
            }),
        )),
        "tools/list" => Some((
            "result",
            json!({ "tools": [{
                "name": "ping", "description": "Answers pong.", "inputSchema": { "type": "object" },
            }] }),
        )),
        _ => None,
    };
    rpc_reply(&request, outcome)
}
