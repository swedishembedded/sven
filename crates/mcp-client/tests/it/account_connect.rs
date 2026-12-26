// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting agents to the
// services their people use without the agents holding any sign-in, for its
// clients. If your team needs expertise in MCP and OAuth integration then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! Adding a server to the signed-in person's account (`sven mcp add` while
//! signed in): the machine's key goes to the token endpoint alone, the
//! account is asked with the short-lived token it traded, and what comes
//! back is the service's sign-in page, or the account's reason for refusing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::{json, Value};
use sven_mcp_client::connect::{
    AccountProvider, ConnectOutcome, ConnectorProvider, ManagerCalls, PromptAnswer, AUTH_TOOL,
    FIND_TOOL,
};
use sven_mcp_client::{McpManager, McpServerConfig, TokenStore};
use sven_test_support::http::{Response, Server};

use super::local_connect::Scripted;
use super::rpc::{rpc_body, rpc_reply};

/// An account that trades `key` for a token and answers `/api/mcp/connect`
/// with `connect` (status, body).
fn account(connect: (u16, &'static str)) -> Server {
    Server::start(move |request| {
        let line = request.request_line();
        let (status, answer) = if line.starts_with("POST /api/mcp/token ") {
            (
                200,
                r#"{"access_token":"short-lived","token_type":"Bearer","expires_in":300}"#,
            )
        } else if line.starts_with("POST /api/mcp/connect ") {
            connect
        } else {
            (404, "{}")
        };
        Response::json(status, answer)
    })
}

fn exchange(origin: &str) -> sven_mcp_client::TokenExchange {
    sven_mcp_client::TokenExchange {
        url: format!("{origin}/api/mcp/token"),
        key: "machine-key".into(),
    }
}

#[tokio::test]
async fn the_account_adds_it_with_a_traded_token_and_gives_back_the_sign_in_page() {
    let account = account((
        200,
        r#"{"connector":{"id":"c1","name":"GitHub"},"signInUrl":"https://github.com/login/oauth/authorize?state=s"}"#,
    ));
    let origin = account.url();
    let connection = sven_mcp_client::connect_account(
        &exchange(&origin),
        &format!("{origin}/api/mcp"),
        "GitHub",
        "https://api.githubcopilot.com/mcp/",
    )
    .await
    .unwrap();
    assert_eq!(connection.connector.name, "GitHub");
    assert_eq!(
        connection.sign_in_url,
        "https://github.com/login/oauth/authorize?state=s"
    );

    let seen = account.requests();
    let [token, connect] = seen.as_slice() else {
        panic!("expected a token trade then the connect, saw {seen:?}");
    };
    let (token_head, connect_head) = (token.head.to_lowercase(), connect.head.to_lowercase());
    assert!(token.request_line().starts_with("POST /api/mcp/token "));
    assert!(token_head.contains("authorization: bearer machine-key"));
    assert!(connect.request_line().starts_with("POST /api/mcp/connect "));
    assert!(
        connect_head.contains("authorization: bearer short-lived"),
        "the account is asked with the traded token"
    );
    assert!(
        !connect_head.contains("machine-key"),
        "the key goes to the token endpoint alone"
    );
    let body: serde_json::Value = serde_json::from_slice(&connect.body).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"name": "GitHub", "url": "https://api.githubcopilot.com/mcp/"})
    );
}

#[tokio::test]
async fn a_refusal_says_the_accounts_reason() {
    let account = account((
        400,
        r#"{"error":"only a computer you connected adds a connector"}"#,
    ));
    let origin = account.url();
    let refused = sven_mcp_client::connect_account(
        &exchange(&origin),
        &format!("{origin}/api/mcp/"),
        "GitHub",
        "https://api.githubcopilot.com/mcp/",
    )
    .await
    .unwrap_err();
    assert!(
        format!("{refused:#}").contains("only a computer you connected adds a connector"),
        "{refused:#}"
    );
}

#[tokio::test]
async fn a_server_without_the_connect_endpoint_says_what_to_do_instead() {
    let account = account((404, "<html>Not found</html>"));
    let origin = account.url();
    let refused = sven_mcp_client::connect_account(
        &exchange(&origin),
        &format!("{origin}/api/mcp"),
        "github",
        "https://api.githubcopilot.com/mcp/",
    )
    .await
    .unwrap_err();
    let text = format!("{refused:#}");
    assert!(
        text.contains("does not offer adding servers to your account yet"),
        "{text}"
    );
    assert!(text.contains("--local"), "{text}");
}

/// The account's MCP server: it offers the two connect tools and one tool of
/// a connected service, and answers a request for the person's decision as
/// pending until its second poll.
fn account_mcp() -> Server {
    account_mcp_offering(&[FIND_TOOL, AUTH_TOOL, "github_me__ping"])
}

fn account_mcp_offering(tools: &'static [&'static str]) -> Server {
    let polls = Arc::new(AtomicUsize::new(0));
    Server::start(move |http| {
        let request = rpc_body(http);
        let origin = format!("http://{}", http.header("host").unwrap_or_default());
        let tool = |name: &str| {
            json!({"name": name, "description": "-", "inputSchema": {"type": "object"},
                                      "_meta": {"com.swedishembedded/approval": "allow"}})
        };
        let outcome = match request["method"].as_str().unwrap_or_default() {
            "server/discover" => Some(("error", json!({"code": -32601, "message": "unknown"}))),
            "initialize" => Some((
                "result",
                json!({"protocolVersion": "2025-11-25", "capabilities": {"tools": {}},
                       "serverInfo": {"name": "account", "version": "1"}}),
            )),
            "tools/list" => Some((
                "result",
                json!({"tools": tools.iter().map(|t| tool(t)).collect::<Vec<_>>()}),
            )),
            "tools/call" => {
                let args = &request["params"]["arguments"];
                let answer = if args.get("connector").is_some() {
                    json!({"state": "pending", "request": "r1", "name": "GitHub",
                           "host": "api.githubcopilot.com",
                           "url": format!("{origin}/settings/connectors/connect/r1")})
                } else if polls.fetch_add(1, Ordering::SeqCst) == 0 {
                    json!({"state": "pending", "request": "r1"})
                } else {
                    json!({"state": "connected", "name": "GitHub", "tool_prefix": "github_me__"})
                };
                Some((
                    "result",
                    json!({"content": [{"type": "text", "text": answer.to_string()}],
                           "structuredContent": answer}),
                ))
            }
            _ => None,
        };
        rpc_reply(&request, outcome)
    })
}

/// Through the account's server the person decides on the account's own page:
/// the pair the model calls is hidden from its tool list, every call carries
/// the session, and the answer ends with the new tools' prefix.
#[tokio::test]
async fn a_service_is_connected_through_the_accounts_server_with_the_session_named() {
    let server = account_mcp();
    let origin = server.url();
    let dir = tempfile::tempdir().unwrap();
    let (events, _unread) = tokio::sync::mpsc::channel(64);
    let mut config = McpServerConfig::bearer_http(&format!("{origin}/mcp"), "key");
    config
        .request_meta
        .insert("sven/session".into(), "session-1".into());
    config.hidden_tools = vec![FIND_TOOL.into(), AUTH_TOOL.into()];
    config.states_approvals = true;
    let manager = McpManager::with_token_store(
        [("connectors".to_string(), config)].into(),
        events,
        false,
        TokenStore::new(dir.path().join("mcp-oauth.json")),
    );
    manager.connect("connectors").await.unwrap();

    let names: Vec<String> = manager
        .tools()
        .await
        .iter()
        .map(|t| sven_tool_api::Tool::name(t).to_string())
        .collect();
    assert_eq!(names, ["connectors-github_me__ping"], "the pair is hidden");
    assert!(manager.server_offers("connectors", AUTH_TOOL).await);
    // The account says that this tool runs without asking, and is believed.
    let tools = manager.tools().await;
    let policy = sven_tool_api::Tool::default_policy(&tools[0]);
    assert_eq!(policy, sven_tool_api::ApprovalPolicy::Auto);

    let provider = AccountProvider::new(
        Arc::new(ManagerCalls::new(Arc::clone(&manager), "connectors")),
        &origin,
        "connectors",
    )
    .with_poll(std::time::Duration::from_millis(10));
    let person = Scripted::new(PromptAnswer::Accept);
    let outcome = provider.connect("offer:github", &person).await.unwrap();
    assert_eq!(
        outcome,
        ConnectOutcome::Connected {
            name: "GitHub".into(),
            tool_prefix: "github_me__".into(),
            tools: 1
        }
    );
    let [asked] = person
        .asked()
        .try_into()
        .unwrap_or_else(|a: Vec<_>| panic!("asked once, was asked {}", a.len()));
    assert_eq!(
        asked.link.as_deref(),
        Some(format!("{origin}/settings/connectors/connect/r1").as_str())
    );

    let calls: Vec<Value> = server
        .requests()
        .iter()
        .map(rpc_body)
        .filter(|body| body["method"] == "tools/call")
        .collect();
    assert_eq!(calls.len(), 3, "the ask, then two polls");
    for call in calls {
        assert_eq!(
            call["params"]["_meta"]["sven/session"], "session-1",
            "{call}"
        );
    }
}

/// An account whose person connected nothing offers only the hidden pair: the
/// model is shown no tool of it, yet the server has answered. A session
/// waits for every one of its servers to answer (not for a tool it shows),
/// so it neither waits out its time for the account nor starts before
/// another server, an editor's, has connected.
#[tokio::test]
async fn a_session_waits_until_every_server_answered_not_for_a_shown_tool() {
    let server = account_mcp_offering(&[FIND_TOOL, AUTH_TOOL]);
    let editor = account_mcp_offering(&["editor_context"]);
    let dir = tempfile::tempdir().unwrap();
    let (events, _unread) = tokio::sync::mpsc::channel(64);
    let mut account = McpServerConfig::bearer_http(&format!("{}/mcp", server.url()), "key");
    account.hidden_tools = vec![FIND_TOOL.into(), AUTH_TOOL.into()];
    let editor_config = McpServerConfig::bearer_http(&format!("{}/mcp", editor.url()), "key");
    let manager = McpManager::with_token_store(
        [
            ("connectors".to_string(), account),
            ("vscode".to_string(), editor_config),
        ]
        .into(),
        events,
        false,
        TokenStore::new(dir.path().join("mcp-oauth.json")),
    );
    assert!(
        !manager.every_server_answered().await,
        "none has answered yet"
    );
    manager.connect("connectors").await.unwrap();
    assert!(
        manager.tools().await.is_empty(),
        "the model is shown neither"
    );
    assert!(
        !manager.every_server_answered().await,
        "the editor's server has not answered yet"
    );
    manager.connect("vscode").await.unwrap();
    assert!(manager.every_server_answered().await);
}
