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

use sven_test_support::http::{Response, Server};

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
