// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent's first
// answer the moment its tool servers are ready for its clients. If your team
// needs expertise in MCP integrations then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec: a session waiting for its MCP servers to answer is released when the
//! last one does, not at the next tick of a clock: a server that answers
//! releases it by its answer, one that fails is an answer too, and one that
//! never answers holds it only until the deadline.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use sven_test_support::http::Server;
use tokio::sync::mpsc;

use super::rpc::{rpc_body, rpc_reply};

/// Longer than any test runs.
const NEVER: Duration = Duration::from_secs(24 * 3600);
/// How long an outcome may take on a slow, loaded machine.
const PATIENCE: Duration = Duration::from_secs(120);

/// An MCP server with no tools whose `initialize` takes `delay`.
fn serve(delay: Duration) -> (Server, String) {
    let server = Server::start(move |http| {
        let request = rpc_body(http);
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => {
                std::thread::sleep(delay);
                Some(json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "slow", "version": "1" },
                }))
            }
            "tools/list" => Some(json!({ "tools": [] })),
            _ => None,
        };
        rpc_reply(&request, result.map(|result| ("result", result)))
    });
    let url = format!("{}/mcp", server.url());
    (server, url)
}

fn manager(url: &str, timeout_secs: u64) -> (Arc<McpManager>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (events, _) = mpsc::channel(64);
    let config = McpServerConfig {
        transport: McpTransport::Http {
            url: url.into(),
            headers: HashMap::new(),
        },
        timeout_secs,
        ..McpServerConfig::default()
    };
    let manager = McpManager::with_token_store(
        [("connectors".to_string(), config)].into_iter().collect(),
        events,
        false,
        TokenStore::new(dir.path().join("t.json")),
    );
    (manager, dir)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_releases_the_wait_when_it_does() {
    let (_server, url) = serve(Duration::from_millis(300));
    let (manager, _dir) = manager(&url, 10);
    manager.connect_all().await;

    // The backstop looks far later than the test waits for: only the answer
    // can release it.
    let released = manager.wait_until_answered_looking_every(NEVER, NEVER);
    assert!(tokio::time::timeout(PATIENCE, released)
        .await
        .expect("the answer releases the wait"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_fails_is_an_answer() {
    // Nothing listens here.
    let (manager, _dir) = manager("http://127.0.0.1:9/mcp", 2);
    manager.connect_all().await;

    assert!(manager.wait_until_answered(Duration::from_secs(20)).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_never_answers_holds_the_wait_only_until_its_deadline() {
    let (_server, url) = serve(Duration::from_secs(5));
    let (manager, _dir) = manager(&url, 30);
    manager.connect_all().await;

    let started = Instant::now();
    assert!(
        !manager
            .wait_until_answered(Duration::from_millis(300))
            .await
    );
    assert!(started.elapsed() >= Duration::from_millis(300));
}
