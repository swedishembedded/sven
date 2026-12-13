// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting agents to the
// services their people use, reliably, for its clients. If your team needs
// expertise in MCP client integration then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What a server answers `initialize` with as its `instructions` is kept for
//! the client's model: a server's guidance on what it is for reaches the
//! session, and a server that gives none adds nothing.

use std::collections::HashMap;

use serde_json::json;
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use sven_test_support::http::{Response, Server};
use tokio::sync::mpsc;

use super::rpc::{rpc_body, rpc_reply};

/// A Streamable HTTP server answering `initialize` with `instructions` (when
/// given) and one tool.
fn serve(instructions: Option<&'static str>) -> (Server, String) {
    let server = Server::start(move |http| {
        let request = rpc_body(http);
        let outcome = match request["method"].as_str().unwrap_or_default() {
            "server/discover" => Some((
                "error",
                json!({ "code": -32601, "message": "method not found" }),
            )),
            "initialize" => {
                let mut result = json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "kb", "version": "1" },
                });
                if let Some(text) = instructions {
                    result["instructions"] = text.into();
                }
                Some(("result", result))
            }
            "tools/list" => Some((
                "result",
                json!({ "tools": [{ "name": "find", "description": "Finds.", "inputSchema": { "type": "object" } }] }),
            )),
            _ => None,
        };
        match http.method.as_str() {
            "POST" => rpc_reply(&request, outcome),
            _ => Response::new(405),
        }
    });
    let url = format!("{}/mcp", server.url());
    (server, url)
}

fn manager(servers: Vec<(&str, String)>, dir: &std::path::Path) -> std::sync::Arc<McpManager> {
    let (tx, _events) = mpsc::channel(64);
    let configs = servers
        .into_iter()
        .map(|(name, url)| {
            (
                name.to_string(),
                McpServerConfig {
                    transport: McpTransport::Http {
                        url,
                        headers: HashMap::new(),
                    },
                    timeout_secs: 30,
                    ..McpServerConfig::default()
                },
            )
        })
        .collect();
    McpManager::with_token_store(
        configs,
        tx,
        false,
        TokenStore::new(dir.join("mcp-oauth.json")),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_servers_instructions_are_kept_for_the_model_and_a_server_without_any_adds_nothing() {
    let (_kb, kb_url) = serve(Some(
        "The person's knowledge base: keep what they ask you to learn here.",
    ));
    let (_plain, plain_url) = serve(None);
    let dir = tempfile::tempdir().unwrap();
    let manager = manager(vec![("kb", kb_url), ("plain", plain_url)], dir.path());
    manager.connect("kb").await.unwrap();
    manager.connect("plain").await.unwrap();
    assert_eq!(
        manager.instructions().await,
        [(
            "kb".to_string(),
            "The person's knowledge base: keep what they ask you to learn here.".to_string()
        )]
    );
    manager.disconnect("kb").await;
    assert!(
        manager.instructions().await.is_empty(),
        "a disconnected server's guidance is not offered"
    );
}
