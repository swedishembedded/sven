// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that reach tool
// servers from behind controlled egress for its clients. If your team needs
// expertise in confined network access for agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec: an HTTP MCP server is reached through the proxy the process's
//! standard variables name (`HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`), as a
//! model endpoint is, so a host whose only way out is an egress proxy reaches
//! a tool server by name through it.
//!
//! The variables are set once, before any client is built, in a test binary
//! of its own: no other test shares this process's environment.

use std::collections::HashMap;
use std::time::Duration;

use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

#[tokio::test]
async fn an_http_server_is_reached_through_the_proxy_the_environment_names() {
    // The proxy: records the request line it was asked to forward, and
    // answers that it cannot.
    let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let (seen_tx, mut seen) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = proxy.accept().await {
            let mut head = vec![0u8; 4096];
            let n = socket.read(&mut head).await.unwrap_or(0);
            let line = String::from_utf8_lossy(&head[..n])
                .lines()
                .next()
                .unwrap_or_default()
                .to_string();
            let _ = seen_tx.send(line);
            let _ = socket
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )
                .await;
        }
    });
    for name in ["HTTP_PROXY", "http_proxy", "HTTPS_PROXY", "https_proxy"] {
        std::env::set_var(name, format!("http://{address}"));
    }
    for name in ["NO_PROXY", "no_proxy"] {
        std::env::remove_var(name);
    }

    let store = tempfile::tempdir().unwrap();
    let (events, _keep) = mpsc::channel(16);
    let manager = McpManager::with_token_store(
        [(
            "tools".to_string(),
            McpServerConfig {
                transport: McpTransport::Http {
                    url: "http://tools.example.invalid/mcp".into(),
                    headers: HashMap::new(),
                },
                timeout_secs: 5,
                ..McpServerConfig::default()
            },
        )]
        .into_iter()
        .collect(),
        events,
        false,
        TokenStore::new(store.path().join("mcp-oauth.json")),
    );
    assert!(
        manager.connect("tools").await.is_err(),
        "the proxy refused to forward"
    );
    let line = tokio::time::timeout(Duration::from_secs(5), seen.recv())
        .await
        .expect("the proxy was asked")
        .expect("a request line");
    assert!(
        line.contains("http://tools.example.invalid/mcp"),
        "the proxy was asked for the server by name: {line}"
    );
}
