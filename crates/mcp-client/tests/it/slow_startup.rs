// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting agents to the
// services their people use, reliably, for its clients. If your team needs
// expertise in MCP client integration then you can procure our services by
// sending an email to info@swedishembedded.com.
//! A Streamable HTTP server slow to answer its first requests (one still
//! starting, a route compiled on its first request) is still reached: the
//! client's discovery gives up on it, and the late answer to discovery must
//! not be taken for the answer to `initialize`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::json;
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use sven_test_support::http::{Response, Server};
use tokio::sync::mpsc;

use super::rpc::{rpc_body, rpc_reply};

/// A Streamable HTTP server of the 2025-11-25 protocol that holds every
/// request until `hold` after the first arrived (as a server still starting
/// does, or a route compiled on its first request), then answers the newer
/// protocol's `server/discover` as unknown first and `initialize` just
/// after: past the client's discovery timeout, so the late answer to
/// discovery arrives while the client waits for the one to `initialize`.
fn serve_slow_legacy_http(hold: Duration) -> (Server, String) {
    let first = std::sync::OnceLock::<Instant>::new();
    let server = Server::start(move |http| {
        let release = *first.get_or_init(Instant::now) + hold;
        let request = rpc_body(http);
        let method = request["method"].as_str().unwrap_or_default().to_string();
        let outcome = match method.as_str() {
            "server/discover" => Some((
                "error",
                json!({ "code": -32601, "message": "method not found" }),
            )),
            "initialize" => Some((
                "result",
                json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "slow", "version": "1" },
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
        let at = if method == "initialize" {
            release + Duration::from_millis(300)
        } else {
            release
        };
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        match http.method.as_str() {
            "POST" => rpc_reply(&request, outcome),
            _ => Response::new(405),
        }
    });
    let url = format!("{}/mcp", server.url());
    (server, url)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_streamable_http_server_slow_to_answer_its_first_requests_is_still_reached() {
    let (_server, url) = serve_slow_legacy_http(Duration::from_secs(11));
    let dir = tempfile::tempdir().unwrap();
    let (tx, _events) = mpsc::channel(64);
    let config = McpServerConfig {
        transport: McpTransport::Http {
            url,
            headers: HashMap::new(),
        },
        timeout_secs: 30,
        ..McpServerConfig::default()
    };
    let manager = McpManager::with_token_store(
        [("slow".to_string(), config)].into_iter().collect(),
        tx,
        false,
        TokenStore::new(dir.path().join("mcp-oauth.json")),
    );
    manager.connect("slow").await.unwrap();
    let names: Vec<String> = manager
        .tools()
        .await
        .iter()
        .map(|t| sven_tool_api::Tool::name(t).to_string())
        .collect();
    assert_eq!(names, ["slow-ping"]);
}
