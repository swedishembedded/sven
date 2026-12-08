// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! With an egress policy installed, every network tool reaches the listed
//! local server and nothing else. This binary installs one policy for all its
//! tests (a process has one), allowing a local server and the name
//! `service.test`, which resolves to loopback. Nothing here leaves the
//! machine: refused destinations are never connected to, which the counting
//! server proves.

use std::sync::OnceLock;

use serde_json::{json, Value};
use sven_http::egress::{EgressPolicy, NetworkConfig};
use sven_test_support::http::{Response, Server};
use sven_tool_api::tool::{Tool, ToolCall};
use sven_tools_web::{HttpRequestTool, WebFetchTool, WebSearchTool};

struct World {
    allowed: Server,
    /// A second local server the policy does not list.
    forbidden: Server,
}

/// The servers live as long as the process, so they outlive any one test's
/// runtime; the policy is installed once, naming only the allowed one.
fn world() -> &'static World {
    static WORLD: OnceLock<World> = OnceLock::new();
    WORLD.get_or_init(|| {
        let world = World {
            allowed: Server::reply(plain("allowed body")),
            forbidden: Server::reply(plain("SECRET")),
        };
        let policy = EgressPolicy::from_config(&NetworkConfig {
            allow_hosts: Some(vec![
                format!("127.0.0.1:{}", world.allowed.port()),
                "service.test".into(),
                "api.search.brave.com".into(),
            ]),
            resolve: [
                ("service.test".to_string(), "127.0.0.1".parse().unwrap()),
                // The fixed search endpoint, emulated locally.
                (
                    "api.search.brave.com".to_string(),
                    "127.0.0.1".parse().unwrap(),
                ),
            ]
            .into(),
            ..NetworkConfig::default()
        })
        .unwrap();
        sven_http::egress::install(policy).unwrap();
        world
    })
}

fn plain(body: &'static str) -> Response {
    Response::new(200)
        .header("content-type", "text/plain")
        .body(body)
}

fn call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        id: "1".into(),
        name: name.into(),
        args,
    }
}

#[tokio::test]
async fn web_fetch_reaches_the_allowed_server_and_refuses_the_other() {
    let w = world();
    let fetch = WebFetchTool::default();
    let ok = fetch
        .execute(&call(
            "web_fetch",
            json!({"url": format!("http://{}/", w.allowed.addr())}),
        ))
        .await;
    assert!(
        !ok.is_error && ok.content.contains("allowed body"),
        "{}",
        ok.content
    );

    let before = w.forbidden.connections();
    let no = fetch
        .execute(&call(
            "web_fetch",
            json!({"url": format!("http://{}/", w.forbidden.addr())}),
        ))
        .await;
    assert!(
        no.is_error && no.content.contains("network.allow_hosts"),
        "{}",
        no.content
    );
    assert_eq!(
        w.forbidden.connections(),
        before,
        "a refused fetch connected"
    );
}

#[tokio::test]
async fn http_request_refuses_every_destination_outside_the_list() {
    let w = world();
    let tool = HttpRequestTool::default();
    let before = w.forbidden.connections();
    for url in [
        format!("http://{}/", w.forbidden.addr()),
        "https://example.com/".to_string(),
        "http://169.254.169.254/latest/meta-data/".to_string(),
        "http://localhost:1/".to_string(),
    ] {
        let out = tool
            .execute(&call(
                "http_request",
                json!({"url": url, "method": "POST", "body": "x"}),
            ))
            .await;
        assert!(
            out.is_error && out.content.contains("refused"),
            "{url}: {}",
            out.content
        );
    }
    assert_eq!(w.forbidden.connections(), before);
}

#[tokio::test]
async fn a_familiar_name_resolves_to_the_local_emulator() {
    let w = world();
    let out = HttpRequestTool::default()
        .execute(&call(
            "http_request",
            json!({"url": format!("http://service.test:{}/", w.allowed.port())}),
        ))
        .await;
    // The name is allowed (no port rule) and mapped to loopback.
    assert!(
        !out.is_error && out.content.contains("allowed body"),
        "{}",
        out.content
    );
}

/// The search endpoint is a host like any other: not in the list it is
/// refused by name; listed and mapped it is dialled at the mapped address
/// (nothing listens on 443 here, so the failure is a connection, not a
/// refusal); and its key is the configured one.
#[tokio::test]
async fn the_search_endpoint_is_governed_by_the_list_and_the_resolver() {
    world();
    let args = json!({"query": "anything"});
    let mapped = WebSearchTool::brave(Some("key".into()))
        .execute(&call("web_search", args.clone()))
        .await;
    assert!(
        mapped.is_error
            && mapped.content.contains("tcp connect")
            && !mapped.content.contains("network egress"),
        "{}",
        mapped.content
    );

    let service = WebSearchTool {
        backend: sven_tools_web::SearchBackend::Sven(sven_tools_web::SvenEndpoint {
            base_url: "https://search.elsewhere.test/v1".into(),
            api_key: "k".into(),
        }),
    };
    let refused = service.execute(&call("web_search", args)).await;
    assert!(
        refused.is_error && refused.content.contains("search.elsewhere.test"),
        "{}",
        refused.content
    );
    assert!(refused.content.contains("network.allow_hosts"));
}

/// `public_only` (a hosted default) must not silently defeat the operator's
/// policy: with one installed the allow list is the authority, so an allowed
/// loopback emulator is reachable even by a public-only tool, and a host
/// outside the list is still refused.
#[tokio::test]
async fn an_installed_policy_replaces_public_only() {
    let w = world();
    let url = format!("http://{}/", w.allowed.addr());
    let fetched = WebFetchTool::default()
        .public_only()
        .execute(&call("web_fetch", json!({"url": url})))
        .await;
    assert!(
        !fetched.is_error && fetched.content.contains("allowed body"),
        "{}",
        fetched.content
    );
    let requested = HttpRequestTool::default()
        .public_only()
        .execute(&call(
            "http_request",
            json!({"url": format!("http://{}/", w.forbidden.addr())}),
        ))
        .await;
    assert!(requested.is_error && requested.content.contains("network.allow_hosts"));
}
