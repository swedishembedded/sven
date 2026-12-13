// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for signing agents in to OAuth
// protected services without leaking or misdirecting tokens for its clients.
// If your team needs expertise in OAuth security for MCP clients then you can
// procure our services by sending an email to info@swedishembedded.com.
//! Signing in to an OAuth-protected MCP server against a local authorization
//! server: the issuer of the authorization response is checked (RFC 9207)
//! and the token is bound to the MCP server (RFC 8707 `resource`).

use std::sync::{Arc, Mutex};

use sven_mcp_client::auth::{discover, sign_in, SignIn, TokenStore};
use sven_mcp_client::McpOAuthConfig;

use super::stand_in::{authorization_server, Seen};

/// The person's browser: follows the sign-in page to where the
/// authorization server sends it back, and goes there.
pub(super) fn browser() -> impl Fn(&str) + Send + Sync {
    |auth_url: &str| {
        let auth_url = auth_url.to_string();
        tokio::spawn(async move {
            let http = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let answer = http.get(&auth_url).send().await.unwrap();
            let back = answer.headers()["location"].to_str().unwrap().to_string();
            let _ = http.get(back).send().await;
        });
    }
}

async fn run(
    iss_in_response: Option<String>,
) -> (anyhow::Result<()>, TokenStore, String, Arc<Mutex<Seen>>) {
    run_with(iss_in_response, true, None).await.0
}

/// A sign-in against a server that does or does not let clients register,
/// with `client_id` configured or not; and whether a browser was opened.
async fn run_with(
    iss_in_response: Option<String>,
    registration: bool,
    client_id: Option<&str>,
) -> (
    (anyhow::Result<()>, TokenStore, String, Arc<Mutex<Seen>>),
    bool,
) {
    let (server, seen) = authorization_server(iss_in_response, registration);
    let origin = server.url();
    let mcp = format!("{origin}/mcp");
    let dir = tempfile::tempdir().unwrap().keep();
    let store = Arc::new(TokenStore::new(dir.join("mcp-oauth.json")));
    let oauth = McpOAuthConfig {
        // Port 0: the system picks a free one as it binds (a port chosen
        // first and bound later can be taken meanwhile by a parallel test).
        callback_port: Some(0),
        client_id: client_id.map(str::to_string),
        client_secret: client_id.map(|_| "the-secret".to_string()),
        ..McpOAuthConfig::default()
    };
    let key = TokenStore::key("srv", &mcp);
    let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let follow = browser();
    let flag = Arc::clone(&opened);
    let present = move |url: &str| {
        flag.store(true, std::sync::atomic::Ordering::SeqCst);
        follow(url);
    };
    let result = sign_in(
        &store,
        SignIn {
            name: "fixture",
            key: &key,
            url: &mcp,
            oauth: Some(&oauth),
            challenge: None,
            present: &present,
            pasted: None,
        },
    )
    .await;
    let store = Arc::try_unwrap(store).ok().unwrap();
    let opened = opened.load(std::sync::atomic::Ordering::SeqCst);
    ((result, store, key, seen), opened)
}

#[tokio::test]
async fn a_sign_in_binds_the_token_to_the_server_and_keeps_its_issuer() {
    let (result, store, key, seen) = run(None).await;
    result.unwrap();
    let kept = store.load(&key).unwrap().expect("the sign-in is kept");
    assert_eq!(kept.client_id, "registered");
    assert!(kept
        .issuer
        .as_deref()
        .is_some_and(|i| i.starts_with("http://127.0.0.1:")));
    let seen = seen.lock().unwrap();
    let resource = |s: &str| {
        url::form_urlencoded::parse(s.as_bytes())
            .find(|(k, _)| k == "resource")
            .map(|(_, v)| v.into_owned())
    };
    let authorize = seen.authorize_query.as_deref().unwrap();
    assert!(
        resource(authorize).is_some_and(|r| r.ends_with("/mcp")),
        "{authorize}"
    );
    let token = seen.token_body.as_deref().unwrap();
    assert!(
        resource(token).is_some_and(|r| r.ends_with("/mcp")),
        "{token}"
    );
}

#[tokio::test]
async fn a_response_from_another_issuer_signs_in_nothing() {
    let (result, store, key, seen) = run(Some("https://attacker.example".into())).await;
    let err = format!(
        "{:#}",
        result.expect_err("a mix-up attack must fail the sign-in")
    );
    assert!(err.to_lowercase().contains("issuer"), "{err}");
    assert!(store
        .load(&key)
        .unwrap()
        .is_none_or(|c| c.token_response.is_none()));
    assert!(
        seen.lock().unwrap().token_body.is_none(),
        "the code was never exchanged"
    );
}

/// A server that refuses the sign-in sven kept for it: the sign-in is
/// forgotten and the person asked for a new one, rather than the browser
/// opening in a loop or the server failing for good.
#[tokio::test]
async fn a_refused_sign_in_is_forgotten_and_a_new_one_asked_for() {
    use sven_mcp_client::{McpEvent, McpManager, McpServerConfig, McpTransport, ServerStatus};
    let (server, _) = authorization_server(None, true);
    let origin = server.url();
    let mcp = format!("{origin}/mcp");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mcp-oauth.json");
    let key = TokenStore::key("srv", &mcp);
    std::fs::write(
        &path,
        serde_json::json!({ key.clone(): {
            "client_id": "registered",
            "token_response": {"access_token": "stale", "token_type": "bearer"},
            "issuer": origin,
        }})
        .to_string(),
    )
    .unwrap();
    let config = McpServerConfig {
        transport: McpTransport::Http {
            url: mcp.clone(),
            headers: Default::default(),
        },
        timeout_secs: 10,
        ..McpServerConfig::default()
    };
    let (tx, mut events) = tokio::sync::mpsc::channel(16);
    let manager = McpManager::with_token_store(
        [("srv".to_string(), config)].into(),
        tx,
        true,
        TokenStore::new(path.clone()),
    );
    assert!(manager.connect("srv").await.is_err());
    let asked = tokio::time::timeout(std::time::Duration::from_secs(15), async {
        loop {
            match events.recv().await {
                Some(McpEvent::AuthRequired { server, .. }) => break server,
                Some(McpEvent::AuthStarted { .. }) => panic!("the browser must not open again"),
                Some(_) => {}
                None => panic!("no AuthRequired"),
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(asked, "srv");
    assert!(TokenStore::new(path).load(&key).unwrap().is_none());
    assert!(matches!(
        manager.server_statuses().await[0].status,
        ServerStatus::NeedsAuth { .. }
    ));
}

/// A server that lets nobody register (GitHub's does not) cannot be signed
/// in to without a client of one's own: refused before any browser opens,
/// saying what works instead.
#[tokio::test]
async fn a_server_that_lets_nobody_register_is_refused_with_what_to_do() {
    let ((result, _, _, seen), opened) = run_with(None, false, None).await;
    let message = format!("{:#}", result.unwrap_err());
    assert!(
        !opened,
        "a browser was opened for a sign-in that cannot work"
    );
    assert!(seen.lock().unwrap().authorize_query.is_none());
    for hint in [
        "--client-id",
        "--header",
        "sven auth login",
        "sven mcp add fixture ",
    ] {
        assert!(message.contains(hint), "{hint} missing from: {message}");
    }
    assert!(
        message.starts_with("fixture does not let"),
        "the server is named as the person named it: {message}"
    );
}

/// With a client of one's own configured, that client signs in.
#[tokio::test]
async fn a_configured_client_signs_in_where_nobody_may_register() {
    let ((result, _, _, seen), opened) = run_with(None, false, Some("own-app")).await;
    result.unwrap();
    assert!(opened);
    let query = seen.lock().unwrap().authorize_query.clone().unwrap();
    assert!(query.contains("client_id=own-app"), "{query}");
}

/// A browser on another machine cannot reach sven's loopback callback: the
/// person pastes the address it ended on, and the sign-in completes from it
/// (registration, PKCE and the issuer check all the same).
#[tokio::test]
async fn a_pasted_redirect_address_completes_the_sign_in() {
    let (server, _) = authorization_server(None, true);
    let origin = server.url();
    let mcp = format!("{origin}/mcp");
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(TokenStore::new(dir.path().join("mcp-oauth.json")));
    let key = TokenStore::key("srv", &mcp);
    let (pasted_tx, pasted) = tokio::sync::mpsc::channel(4);
    // The page opens "elsewhere"; the person copies where it ended and pastes.
    let present = move |auth_url: &str| {
        let (auth_url, pasted_tx) = (auth_url.to_string(), pasted_tx.clone());
        tokio::spawn(async move {
            let http = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap();
            let answer = http.get(&auth_url).send().await.unwrap();
            let back = answer.headers()["location"].to_str().unwrap().to_string();
            pasted_tx.send(back).await.unwrap();
        });
    };
    // Port 0: a free port the system picks, never the fixed default one
    // another process may hold.
    let oauth = McpOAuthConfig {
        callback_port: Some(0),
        ..McpOAuthConfig::default()
    };
    sign_in(
        &store,
        SignIn {
            name: "fixture",
            key: &key,
            url: &mcp,
            oauth: Some(&oauth),
            challenge: None,
            present: &present,
            pasted: Some(pasted),
        },
    )
    .await
    .unwrap();
    assert!(store.load(&key).unwrap().unwrap().token_response.is_some());
}

/// Finding out how a server signs in is read-only: it names the
/// authorization server and says whether sven could register there, and the
/// service sees no registration and no authorization request.
#[tokio::test]
async fn discovery_names_the_authorization_server_and_registers_nothing() {
    for registration in [true, false] {
        let (server, seen) = authorization_server(None, registration);
        let mcp = format!("{}/mcp", server.url());
        let found = discover(&mcp).await.unwrap();
        assert_eq!(found.authorization_host(), Some("127.0.0.1"));
        assert_eq!(found.can_register(&McpOAuthConfig::default()), registration);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.registrations, 0, "discovery registered a client");
        assert!(
            seen.authorize_query.is_none(),
            "discovery started a sign-in"
        );
    }
}
