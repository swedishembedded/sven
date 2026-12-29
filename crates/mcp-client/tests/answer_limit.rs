// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting agents to tool
// servers that answer with more than anyone planned for, for its clients. If
// your team needs expertise in Model Context Protocol integration then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Spec: a long answer arrives whole over either transport, and one longer
//! than the server's `max_answer_mb` fails its call at once, saying so, with
//! the connection as good as before.
//!
//! The stdio server is this binary itself, started again with `--serve`, so
//! the suite has its own `main` (`harness = false`), which answers a test
//! runner's command line as libtest does (`own_main`).

mod own_main;

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sven_mcp_client::{McpManager, McpServerConfig, McpTransport, TokenStore};
use sven_test_support::http::{Response, Server};
use tokio::sync::mpsc;

const SERVE: &str = "--serve";
const MIB: usize = 1024 * 1024;
/// Far past the time any answer here takes, and far before a call that is
/// told nothing would end.
const AT_ONCE: Duration = Duration::from_secs(60);
const TIMEOUT_SECS: u64 = 240;

/// The answer to `request`; `None` to a notification. The tool `fill` says as
/// many MiB as its name ends in.
fn answer(request: &Value) -> Option<String> {
    let id = request.get("id")?;
    let method = request["method"].as_str().unwrap_or_default();
    let result = match method {
        "initialize" => json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "long", "version": "1"},
        }),
        "tools/list" => json!({"tools": [{
            "name": "fill_40", "description": "Says 40 MiB.", "inputSchema": {"type": "object"},
        }]}),
        "tools/call" => {
            let name = request["params"]["name"].as_str().unwrap_or_default();
            let mb: usize = name.trim_start_matches("fill_").parse().unwrap_or(0);
            json!({"content": [{"type": "text", "text": "x".repeat(mb * MIB)}]})
        }
        _ => {
            let error = json!({"code": -32601, "message": "method not found"});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string());
        }
    };
    // `id` last, as many servers write it.
    Some(format!(
        r#"{{"result":{result},"jsonrpc":"2.0","id":{id}}}"#
    ))
}

fn serve_stdio() {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let request = serde_json::from_str(&line.unwrap()).unwrap();
        if let Some(answer) = answer(&request) {
            writeln!(out, "{answer}").unwrap();
            out.flush().unwrap();
        }
    }
}

fn serve_http(events: bool) -> (Server, McpTransport) {
    let server = Server::start(move |http| {
        let request = serde_json::from_slice(&http.body).unwrap_or_default();
        match answer(&request) {
            _ if http.method != "POST" => Response::new(405),
            None => Response::new(202),
            Some(answer) if events => Response::new(200)
                .header("content-type", "text/event-stream")
                .body(format!("data: {answer}\n\n")),
            Some(answer) => Response::new(200)
                .header("content-type", "application/json")
                .body(answer),
        }
    });
    let transport = McpTransport::Http {
        url: format!("{}/mcp", server.url()),
        headers: HashMap::new(),
    };
    (server, transport)
}

/// 40 MiB pass the default, and the same answer is refused by a server that
/// may say 8.
async fn check(name: &str, transport: McpTransport) {
    let config = |max_answer_mb| McpServerConfig {
        transport: transport.clone(),
        timeout_secs: TIMEOUT_SECS,
        max_answer_mb,
        ..McpServerConfig::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let (tx, _events) = mpsc::channel(64);
    let manager: Arc<McpManager> = McpManager::with_token_store(
        HashMap::from([("wide".into(), config(0)), ("narrow".into(), config(8))]),
        tx,
        false,
        TokenStore::new(dir.path().join("mcp-oauth.json")),
    );
    for server in ["wide", "narrow"] {
        manager.connect(server).await.unwrap();
    }
    let whole = manager
        .call_tool("wide", "fill_40", &json!({}))
        .await
        .unwrap();
    let whole = sven_mcp_client::bridge::tool_output("c", whole);
    assert_eq!(whole.content.len(), 40 * MIB, "{name}");

    let started = Instant::now();
    let refused = manager.call_tool("narrow", "fill_40", &json!({})).await;
    let took = started.elapsed();
    let why = format!("{:#}", refused.unwrap_err());
    println!("{name}: refused after {took:?}: {why}");
    assert!(took < AT_ONCE, "{name}: {took:?}");
    assert!(
        why.contains("8 MiB") || why.contains(&(8 * MIB).to_string()),
        "{name}: {why}"
    );

    let after = manager
        .call_tool("narrow", "fill_1", &json!({}))
        .await
        .unwrap();
    let after = sven_mcp_client::bridge::tool_output("c", after);
    assert_eq!(after.content.len(), MIB, "{name}: the connection goes on");
}

/// The cases: the stdio server, and the HTTP server answering in one body or
/// as events.
const CASES: [&str; 3] = ["stdio", "http_one_body", "http_events"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == SERVE) {
        return serve_stdio();
    }
    let (filter, exact) = match own_main::asked(&args) {
        own_main::Asked::List { ignored } => return own_main::list(&CASES, ignored),
        own_main::Asked::Run { filter, exact } => (filter, exact),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut passed = 0;
    for case in CASES {
        if !own_main::selected(case, filter.as_deref(), exact) {
            continue;
        }
        runtime.block_on(async {
            match case {
                "stdio" => {
                    let stdio = McpTransport::Stdio {
                        command: std::env::current_exe().unwrap().display().to_string(),
                        args: vec![SERVE.into()],
                    };
                    check("stdio", stdio).await;
                }
                http => {
                    let events = http == "http_events";
                    let (_server, transport) = serve_http(events);
                    check(
                        if events {
                            "http, events"
                        } else {
                            "http, one body"
                        },
                        transport,
                    )
                    .await;
                }
            }
        });
        println!("test {case} ... ok");
        passed += 1;
    }
    println!("\ntest result: ok. {passed} passed; 0 failed");
}
