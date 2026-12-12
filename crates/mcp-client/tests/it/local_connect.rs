// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent ask a person
// to connect a tool server without the agent ever acting for them, for its
// clients. If your team needs expertise in consent flows for MCP connectors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Connecting a server from this machine at an agent's request, against a
//! stand-in OAuth and MCP service with a scripted person: nothing is
//! registered, written or opened before the person accepts, a declined or
//! failed attempt leaves nothing behind, and an accepted one ends connected.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sven_mcp_client::connect::{
    ConnectOutcome, ConnectPrompt, ConnectorProvider, Destination, LocalProvider, LocalSettings,
    PersonPrompt, PromptAnswer, SignInKind, Source,
};
use sven_mcp_client::{McpEvent, McpManager, McpOAuthConfig, TokenStore};
use sven_test_support::http::Server;
use tokio::sync::mpsc;

use super::sign_in::browser;
use super::stand_in::{authorization_server, Seen};

/// A person who gives the same answer every time and remembers what they
/// were asked.
pub(super) struct Scripted {
    pub(super) answer: PromptAnswer,
    pub(super) asked: Mutex<Vec<ConnectPrompt>>,
}

impl Scripted {
    pub(super) fn new(answer: PromptAnswer) -> Self {
        Self {
            answer,
            asked: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn asked(&self) -> Vec<ConnectPrompt> {
        self.asked.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl PersonPrompt for Scripted {
    async fn ask(&self, prompt: ConnectPrompt) -> PromptAnswer {
        self.asked.lock().unwrap().push(prompt);
        self.answer
    }
}

/// A person whose browser is elsewhere: asked to paste the address their
/// browser ended on, they do the browser's part against the stand-in and
/// paste what it came back with, as each entry of `pastes` says. Accepts the
/// connection itself.
struct Pasting {
    pastes: Mutex<std::collections::VecDeque<Paste>>,
    asked_to_paste: std::sync::atomic::AtomicUsize,
}

enum Paste {
    /// The address the browser ends on.
    Right,
    /// The same address with the sign-in's `state` swapped.
    WrongState,
    /// Never answers; whether the question is dropped is what is watched.
    Never(Arc<std::sync::atomic::AtomicBool>),
}

/// Sets a flag when dropped: the question was withdrawn.
struct Withdrawn(Arc<std::sync::atomic::AtomicBool>);

impl Drop for Withdrawn {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Pasting {
    fn new(pastes: Vec<Paste>) -> Self {
        Self {
            pastes: Mutex::new(pastes.into()),
            asked_to_paste: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    fn asked(&self) -> usize {
        self.asked_to_paste
            .load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl PersonPrompt for Pasting {
    async fn ask(&self, _: ConnectPrompt) -> PromptAnswer {
        PromptAnswer::Accept
    }

    async fn paste_address(&self, link: &str) -> Option<String> {
        let paste = self.pastes.lock().unwrap().pop_front()?;
        self.asked_to_paste
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // The browser follows the sign-in page to where the authorization
        // server sends it back.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let back = http.get(link).send().await.unwrap().headers()["location"]
            .to_str()
            .unwrap()
            .to_owned();
        match paste {
            Paste::Right => Some(back),
            Paste::WrongState => Some(
                url::Url::parse(&back)
                    .map(|mut url| {
                        let others: Vec<_> = url
                            .query_pairs()
                            .filter(|(k, _)| k != "state")
                            .map(|(k, v)| (k.into_owned(), v.into_owned()))
                            .collect();
                        url.query_pairs_mut()
                            .clear()
                            .extend_pairs(others)
                            .append_pair("state", "not-this-sign-in");
                        url.to_string()
                    })
                    .unwrap(),
            ),
            Paste::Never(flag) => {
                let _withdrawn = Withdrawn(flag);
                // This browser does reach sven: the sign-in finishes without
                // the pasted address, which withdraws the question.
                tokio::spawn(async move {
                    let _ = http.get(back).send().await;
                });
                std::future::pending().await
            }
        }
    }
}

/// Anything goes: the stand-in is on a loopback address over http.
fn any_address(_: &url::Url) -> Result<(), String> {
    Ok(())
}

struct Fixture {
    service: Server,
    seen: Arc<Mutex<Seen>>,
    manager: Arc<McpManager>,
    provider: LocalProvider,
    config_file: PathBuf,
    store_file: PathBuf,
    mcp: String,
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A manager that signs in interactively (or not), a provider for it that
/// reaches the stand-in, and a person's browser that follows every sign-in
/// link the manager shows.
fn fixture(iss_in_response: Option<String>, interactive: bool) -> Fixture {
    fixture_with(iss_in_response, interactive, true)
}

/// [`fixture`] with the person's browser (`browser_follows`) following the
/// sign-in links the manager shows, or not: a browser elsewhere never does,
/// and pastes an address instead.
fn fixture_with(
    iss_in_response: Option<String>,
    interactive: bool,
    browser_follows: bool,
) -> Fixture {
    let (service, seen) = authorization_server(iss_in_response, true);
    let mcp = format!("{}/mcp", service.url());
    let dir = tempfile::tempdir().unwrap().keep();
    let store_file = dir.join("mcp-oauth.json");
    let (events_tx, mut events) = mpsc::channel(64);
    let manager = McpManager::with_token_store(
        Default::default(),
        events_tx,
        interactive,
        TokenStore::new(store_file.clone()),
    );
    manager.set_page_opener(|_| true);
    let follow = browser();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let (McpEvent::SignInLink { url, .. }, true) = (event, browser_follows) {
                follow(&url);
            }
        }
    });
    let port = free_port();
    let config_file = dir.join("config.yaml");
    let provider = LocalProvider::with_settings(
        Arc::clone(&manager),
        LocalSettings {
            address_rule: any_address,
            config_file: Some(config_file.clone()),
            offer_paste: !browser_follows,
            oauth: Some(McpOAuthConfig {
                redirect_uri: Some(format!("http://127.0.0.1:{port}/callback")),
                callback_port: Some(port),
                ..McpOAuthConfig::default()
            }),
        },
    );
    Fixture {
        service,
        seen,
        manager,
        provider,
        config_file,
        store_file,
        mcp,
    }
}

impl Fixture {
    /// Nothing was registered at the service, no sign-in started, nothing
    /// written to the configuration, no credential kept, no server added.
    async fn assert_nothing_left_behind(&self) {
        assert!(self.manager.server_statuses().await.is_empty());
        let seen = self.seen.lock().unwrap();
        assert_eq!(seen.registrations, 0, "a client was registered");
        assert!(seen.authorize_query.is_none(), "a sign-in was started");
        assert!(!self.config_file.exists(), "the configuration was written");
        assert!(!self.store_file.exists(), "a credential was kept");
    }
}

#[tokio::test]
async fn finding_by_address_names_the_authorization_host_and_registers_nothing() {
    let f = fixture(None, true);
    let found = f.provider.find(&f.mcp).await.unwrap();
    let [candidate] = found.as_slice() else {
        panic!("expected the one address, found {found:?}");
    };
    assert_eq!(candidate.url, f.mcp);
    assert_eq!(candidate.source, Source::Discovered);
    assert_eq!(
        candidate.sign_in,
        SignInKind::OAuth {
            host: "127.0.0.1".into()
        }
    );
    f.assert_nothing_left_behind().await;
}

#[tokio::test]
async fn a_declining_person_leaves_nothing_behind() {
    let f = fixture(None, true);
    let person = Scripted::new(PromptAnswer::Decline);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    assert!(matches!(outcome, ConnectOutcome::Declined), "{outcome:?}");
    let [asked] = person.asked().try_into().unwrap_or_else(|a: Vec<_>| {
        panic!("the person is asked exactly once, was asked {}", a.len())
    });
    assert_eq!(asked.host, "127.0.0.1");
    assert_eq!(asked.sign_in_host.as_deref(), Some("127.0.0.1"));
    assert!(asked.link.is_none());
    assert_eq!(
        asked.destination,
        Destination::ThisMachine {
            config_file: f.config_file.clone()
        }
    );
    f.assert_nothing_left_behind().await;
}

#[tokio::test]
async fn an_accepting_person_ends_connected_with_the_entry_written_and_tools_listed() {
    let f = fixture(None, true);
    let person = Scripted::new(PromptAnswer::Accept);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    let ConnectOutcome::Connected {
        name,
        tool_prefix,
        tools,
    } = outcome
    else {
        panic!("expected a connection, got {outcome:?}");
    };
    assert_eq!(tool_prefix, format!("{name}-"));
    assert_eq!(tools, 1);
    assert_eq!(f.manager.tool_count(&name).await, 1);
    let written = std::fs::read_to_string(&f.config_file).unwrap();
    assert!(
        written.contains(&f.mcp) && written.contains(&name),
        "{written}"
    );
    assert!(
        !written.contains("allow"),
        "the tool never writes an allow policy: {written}"
    );
    assert_eq!(f.seen.lock().unwrap().registrations, 1);
}

#[tokio::test]
async fn a_failed_sign_in_is_rolled_back_and_says_how_to_do_it_elsewhere() {
    let f = fixture(Some("https://attacker.example".into()), true);
    let person = Scripted::new(PromptAnswer::Accept);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    let ConnectOutcome::Unavailable { why } = outcome else {
        panic!("expected a refusal, got {outcome:?}");
    };
    assert!(why.contains("sven mcp auth"), "{why}");
    let written = std::fs::read_to_string(&f.config_file).unwrap_or_default();
    assert!(!written.contains(&f.mcp), "the entry stayed: {written}");
    assert!(f.manager.server_statuses().await.is_empty());
    let store = TokenStore::new(f.store_file.clone());
    let key = TokenStore::key("127-0-0-1", &f.mcp);
    assert!(store
        .load(&key)
        .unwrap()
        .is_none_or(|c| c.token_response.is_none()));
}

#[tokio::test]
async fn an_address_that_is_not_public_https_is_refused_before_any_request() {
    let f = fixture(None, true);
    let production = LocalProvider::new(Arc::clone(&f.manager));
    let person = Scripted::new(PromptAnswer::Accept);
    for address in [
        f.mcp.as_str(),
        "https://10.0.0.1/mcp",
        "ftp://example.com/mcp",
    ] {
        assert!(production.find(address).await.is_err(), "{address}");
        let outcome = production.connect(address, &person).await.unwrap();
        assert!(
            matches!(outcome, ConnectOutcome::Unavailable { .. }),
            "{address}: {outcome:?}"
        );
    }
    assert!(person.asked().is_empty());
    assert!(f.service.requests().is_empty(), "a request was made");
}

#[tokio::test]
async fn a_session_that_cannot_sign_in_interactively_says_so_without_asking() {
    let f = fixture(None, false);
    let person = Scripted::new(PromptAnswer::Accept);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    let ConnectOutcome::Unavailable { why } = outcome else {
        panic!("expected a refusal, got {outcome:?}");
    };
    assert!(why.contains("sven mcp add --local"), "{why}");
    assert!(person.asked().is_empty());
    f.assert_nothing_left_behind().await;
}

/// A machine whose browser is elsewhere: the sign-in page is shown, the
/// person pastes the address their browser ended on, and that completes the
/// sign-in. An address of another sign-in signs in nothing, and the person is
/// asked again.
#[tokio::test]
async fn an_address_pasted_back_completes_the_sign_in_and_a_wrong_one_signs_in_nothing() {
    let f = fixture_with(None, true, false);
    let person = Pasting::new(vec![Paste::WrongState, Paste::Right]);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    let ConnectOutcome::Connected { name, tools, .. } = outcome else {
        panic!("expected a connection, got {outcome:?}");
    };
    assert_eq!(tools, 1);
    assert_eq!(f.manager.tool_count(&name).await, 1);
    assert_eq!(
        person.asked(),
        2,
        "the wrong address was refused and the person pasted again"
    );
}

/// Where the browser does reach sven, the sign-in finishes on its own and the
/// question to paste is withdrawn.
#[tokio::test]
async fn the_question_to_paste_is_withdrawn_when_the_server_connects() {
    let f = fixture_with(None, true, false);
    let withdrawn = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let person = Pasting::new(vec![Paste::Never(Arc::clone(&withdrawn))]);
    let outcome = f.provider.connect(&f.mcp, &person).await.unwrap();
    assert!(
        matches!(outcome, ConnectOutcome::Connected { .. }),
        "{outcome:?}"
    );
    assert!(
        withdrawn.load(std::sync::atomic::Ordering::SeqCst),
        "the question was still open"
    );
}
