// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use super::*;
use sven_test_support::http::{Response, Server};

fn call(args: Value) -> ToolCall {
    ToolCall {
        id: "c1".into(),
        name: "http_request".into(),
        args,
    }
}

/// Echoes the request it received as the body of a 201.
fn echo_server() -> Server {
    Server::start(|request| {
        let echoed = format!("{}\r\n\r\n{}", request.head, request.body_text());
        Response::new(201)
            .header("content-type", "text/plain")
            .body(echoed)
    })
}

#[tokio::test]
async fn a_post_carries_method_headers_and_body_and_returns_status_and_headers() {
    let server = echo_server();
    let addr = server.addr();
    let out = HttpRequestTool::default()
        .execute(&call(json!({
            "url": format!("http://{addr}/topic"),
            "method": "post",
            "headers": {"X-Title": "hello"},
            "body": "ping"
        })))
        .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.starts_with("HTTP/1.1 201 Created"),
        "{}",
        out.content
    );
    assert!(out.content.contains("content-type: text/plain"));
    assert!(out.content.contains("POST /topic HTTP/1.1"));
    assert!(out.content.to_lowercase().contains("x-title: hello"));
    assert!(out.content.ends_with("ping"));
}

#[tokio::test]
async fn an_endless_answer_is_read_only_up_to_max_bytes() {
    // Far past anything the caller asked for: the reader must hang up.
    let limit = 512 * 1024 * 1024;
    let server = Server::reply(Response::endless(&[b'z'; 16 * 1024], limit));
    let addr = server.addr();
    let out = HttpRequestTool::default()
        .execute(&call(
            json!({"url": format!("http://{addr}/"), "max_bytes": 1000}),
        ))
        .await;
    assert!(!out.is_error, "{}", out.content);
    assert!(
        out.content.contains("cut at max_bytes 1000"),
        "{}",
        out.content
    );
    assert!(
        out.content.contains("max_bytes=") && out.content.contains("4194304"),
        "the next call and its ceiling are named: {}",
        out.content
    );
    assert!(out.content.matches('z').count() == 1000);
    let sent = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(&sent) = server.finished_streams().first() {
                return sent;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the server saw the client hang up");
    assert!(sent < limit);
}

#[tokio::test]
async fn bad_arguments_are_refused_before_anything_is_sent() {
    let tool = HttpRequestTool::default();
    for (args, needle) in [
        (json!({}), "missing 'url'"),
        (json!({"url": "ftp://x/"}), "only http"),
        (
            json!({"url": "http://x/", "method": "TRACE"}),
            "unsupported method",
        ),
        (
            json!({"url": "http://x/", "headers": {"Host": "evil"}}),
            "transport",
        ),
        (
            json!({"url": "http://x/", "headers": {"a": 1}}),
            "must be a string",
        ),
        (
            json!({"url": "http://x/", "body": "a".repeat(MAX_REQUEST_BYTES + 1)}),
            "body larger",
        ),
    ] {
        let out = tool.execute(&call(args)).await;
        assert!(
            out.is_error && out.content.contains(needle),
            "{}",
            out.content
        );
    }
}

#[tokio::test]
async fn a_refused_status_is_an_answer_and_an_unreachable_host_an_error() {
    let server = Server::reply(Response::new(404).body("nope"));
    let addr = server.addr();
    let tool = HttpRequestTool::default();
    let out = tool
        .execute(&call(json!({"url": format!("http://{addr}/")})))
        .await;
    assert!(
        !out.is_error && out.content.starts_with("HTTP/1.1 404"),
        "{}",
        out.content
    );
    let out = tool
        .execute(&call(
            json!({"url": "http://127.0.0.1:1/", "timeout_secs": 2}),
        ))
        .await;
    assert!(out.is_error);
}

#[tokio::test]
async fn public_only_refuses_a_private_literal() {
    let out = HttpRequestTool::default()
        .public_only()
        .execute(&call(json!({"url": "http://127.0.0.1:9/"})))
        .await;
    assert!(
        out.is_error && out.content.contains("public"),
        "{}",
        out.content
    );
}
