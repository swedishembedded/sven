// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent use the
// accounts its person connected without the agent holding any sign-in, for
// its clients. If your team needs expertise in MCP and OAuth integration then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! Connecting through the signed-in account: the account's server finds
//! services and owns the sign-in and the credential; sven asks the person,
//! shows the account's own page, and waits for the account to say it is done.
//!
//! The contract with the account's server is two tools it offers on its MCP
//! endpoint, `connector_find` and `connector_auth`, and nothing else. Every
//! call is answered at once; sven polls `connector_auth` for a request it
//! created until the person has decided. Sven refuses a page that is not on
//! the account's own origin, so a service's own page is never shown as the
//! account's.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rmcp::model::ContentBlock;
use serde_json::{json, Value};
use url::Url;

use super::{
    ConnectOutcome, ConnectPrompt, ConnectorCandidate, ConnectorProvider, Destination,
    PersonPrompt, PromptAnswer, SignInKind, Source, Status,
};
use crate::manager::McpManager;

/// The tool that looks services up, on the account's server.
pub const FIND_TOOL: &str = "connector_find";
/// The tool that asks to connect one, on the account's server.
pub const AUTH_TOOL: &str = "connector_auth";

/// How often a request the person has to decide is asked after.
pub const POLL: Duration = Duration::from_secs(3);
/// How long a request is waited for: the account's own limit for it.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// How long a connected service's tools are waited for.
const TOOLS_WITHIN: Duration = Duration::from_secs(15);

const NOT_OFFERED: &str = "your account's server does not offer connecting from a conversation \
    yet; add it in its settings, or `sven mcp add --local <name> <url>`";

/// What the provider needs of the account's server.
#[async_trait]
pub trait AccountCalls: Send + Sync {
    /// Whether the server offers `tool`.
    async fn offers(&self, tool: &str) -> bool;
    /// Calls `tool` and returns its structured result.
    async fn call(&self, tool: &str, args: Value) -> anyhow::Result<Value>;
    /// How many tools whose session names (`<server>-<tool>`) start with
    /// `prefix` the session has, once there are any or `within` has passed.
    async fn wait_for_tools(&self, prefix: &str, within: Duration) -> usize;
}

/// [`AccountCalls`] over one server of a session's [`McpManager`].
pub struct ManagerCalls {
    manager: Arc<McpManager>,
    server: String,
}

impl ManagerCalls {
    #[must_use]
    pub fn new(manager: Arc<McpManager>, server: &str) -> Self {
        Self {
            manager,
            server: server.to_owned(),
        }
    }

    /// The session's tools whose names (`<server>-<tool>`) start with `prefix`.
    async fn count(&self, prefix: &str) -> usize {
        self.manager
            .tools()
            .await
            .iter()
            .filter(|tool| sven_tool_api::Tool::name(*tool).starts_with(prefix))
            .count()
    }
}

#[async_trait]
impl AccountCalls for ManagerCalls {
    async fn offers(&self, tool: &str) -> bool {
        self.manager.server_offers(&self.server, tool).await
    }

    async fn call(&self, tool: &str, args: Value) -> anyhow::Result<Value> {
        let result = self.manager.call_tool(&self.server, tool, &args).await?;
        let text = result
            .content
            .iter()
            .find_map(|block| match block {
                ContentBlock::Text(t) => Some(t.text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        if result.is_error == Some(true) {
            anyhow::bail!(
                "{}",
                if text.is_empty() {
                    "the account refused"
                } else {
                    &text
                }
            );
        }
        match result.structured_content {
            Some(structured) => Ok(structured),
            None => serde_json::from_str(&text)
                .map_err(|e| anyhow::anyhow!("the account answered something unreadable: {e}")),
        }
    }

    async fn wait_for_tools(&self, prefix: &str, within: Duration) -> usize {
        let mut changes = self.manager.tool_changes();
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let count = self.count(prefix).await;
            if count > 0 {
                return count;
            }
            if tokio::time::timeout_at(deadline, changes.changed())
                .await
                .is_err()
            {
                return 0;
            }
        }
    }
}

/// Finds and connects services through the account the session is signed
/// in to.
pub struct AccountProvider {
    calls: Arc<dyn AccountCalls>,
    /// The account's origin, which the page it names must be on.
    origin: String,
    /// The server's name in the session, which prefixes its tools.
    server: String,
    poll: Duration,
}

impl AccountProvider {
    #[must_use]
    pub fn new(calls: Arc<dyn AccountCalls>, origin: &str, server: &str) -> Self {
        Self {
            calls,
            origin: origin.to_owned(),
            server: server.to_owned(),
            poll: POLL,
        }
    }

    /// Asks after a pending request every `poll`.
    #[must_use]
    pub fn with_poll(mut self, poll: Duration) -> Self {
        self.poll = poll;
        self
    }

    fn on_the_accounts_origin(&self, page: &str) -> bool {
        let origin = |text: &str| {
            Url::parse(text)
                .ok()
                .map(|u| u.origin().ascii_serialization())
        };
        origin(page).is_some_and(|page| Some(page) == origin(&self.origin))
    }

    async fn cancel(&self, request: &str) {
        let _ = self
            .calls
            .call(AUTH_TOOL, json!({"request": request, "cancel": true}))
            .await;
    }

    /// The outcome an answer of the account ends the wait with, if it does.
    async fn finished(&self, answer: &Value) -> Option<ConnectOutcome> {
        let text = |key: &str| answer.get(key).and_then(Value::as_str).map(str::to_owned);
        match answer.get("state").and_then(Value::as_str) {
            Some("connected") => {
                let name = text("name").unwrap_or_default();
                let tool_prefix = text("tool_prefix").unwrap_or_default();
                let tools = if tool_prefix.is_empty() {
                    0
                } else {
                    self.calls
                        .wait_for_tools(&format!("{}-{tool_prefix}", self.server), TOOLS_WITHIN)
                        .await
                };
                Some(ConnectOutcome::Connected {
                    name,
                    tool_prefix,
                    tools,
                })
            }
            Some("declined") => Some(ConnectOutcome::Declined),
            Some("expired") => Some(ConnectOutcome::Expired),
            Some("pending") => None,
            _ => Some(ConnectOutcome::Unavailable {
                why: text("message").unwrap_or_else(|| "the account could not connect it".into()),
            }),
        }
    }
}

fn source_of(name: &str) -> Source {
    match name {
        "catalogue" => Source::Catalogue,
        "account" => Source::Account,
        _ => Source::Discovered,
    }
}

fn candidate_of(entry: &Value) -> Option<ConnectorCandidate> {
    let text = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_owned);
    let sign_in = match entry.pointer("/sign_in/kind").and_then(Value::as_str) {
        Some("oauth") => SignInKind::OAuth {
            host: entry
                .pointer("/sign_in/host")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        },
        Some("none") => SignInKind::None,
        Some("key") => SignInKind::Key,
        _ => SignInKind::Unknown,
    };
    let status = match entry.get("status").and_then(Value::as_str)? {
        "connected" => Status::Connected {
            tool_prefix: text("tool_prefix").unwrap_or_default(),
        },
        "available" => Status::Available,
        _ => Status::Unavailable {
            why: text("why").unwrap_or_default(),
        },
    };
    Some(ConnectorCandidate {
        reference: text("reference")?,
        name: text("name")?,
        url: text("url").unwrap_or_default(),
        source: source_of(
            entry
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ),
        sign_in,
        status,
    })
}

#[async_trait]
impl ConnectorProvider for AccountProvider {
    async fn find(&self, query: &str) -> anyhow::Result<Vec<ConnectorCandidate>> {
        anyhow::ensure!(self.calls.offers(FIND_TOOL).await, NOT_OFFERED);
        let answer = self.calls.call(FIND_TOOL, json!({"query": query})).await?;
        Ok(answer
            .get("connectors")
            .and_then(Value::as_array)
            .map(|found| found.iter().filter_map(candidate_of).collect())
            .unwrap_or_default())
    }

    async fn connect(
        &self,
        reference: &str,
        person: &dyn PersonPrompt,
    ) -> anyhow::Result<ConnectOutcome> {
        if !self.calls.offers(AUTH_TOOL).await {
            return Ok(ConnectOutcome::Unavailable {
                why: NOT_OFFERED.to_owned(),
            });
        }
        let first = self
            .calls
            .call(AUTH_TOOL, json!({"connector": reference}))
            .await?;
        if let Some(outcome) = self.finished(&first).await {
            return Ok(outcome);
        }
        let text = |key: &str| first.get(key).and_then(Value::as_str);
        let (Some(request), Some(page)) = (text("request"), text("url")) else {
            return Ok(ConnectOutcome::Unavailable {
                why: "the account asked for a decision without a page to make it on".into(),
            });
        };
        if !self.on_the_accounts_origin(page) {
            self.cancel(request).await;
            return Ok(ConnectOutcome::Unavailable {
                why: "the account answered a page that is not its own".into(),
            });
        }
        let answer = person
            .ask(ConnectPrompt {
                service: text("name").unwrap_or_default().to_owned(),
                host: text("host").unwrap_or_default().to_owned(),
                sign_in_host: None,
                destination: Destination::Account {
                    origin: self.origin.clone(),
                },
                link: Some(page.to_owned()),
            })
            .await;
        match answer {
            PromptAnswer::Accept => {}
            PromptAnswer::Decline => {
                self.cancel(request).await;
                return Ok(ConnectOutcome::Declined);
            }
            PromptAnswer::NoOne => {
                self.cancel(request).await;
                return Ok(ConnectOutcome::Unavailable {
                    why: "authentication_required: nobody is here to approve; connect it in \
                          your account's settings"
                        .into(),
                });
            }
        }
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            tokio::time::sleep(self.poll).await;
            let answer = self
                .calls
                .call(AUTH_TOOL, json!({"request": request}))
                .await?;
            if let Some(outcome) = self.finished(&answer).await {
                return Ok(outcome);
            }
            if tokio::time::Instant::now() >= deadline {
                self.cancel(request).await;
                return Ok(ConnectOutcome::Expired);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// An account that answers each call of `connector_auth` from a script
    /// and records every call.
    struct Scripted {
        offered: bool,
        answers: Mutex<VecDeque<Value>>,
        /// What it answers once the script is spent.
        then: Value,
        calls: Mutex<Vec<(String, Value)>>,
        waited_for: Mutex<Vec<String>>,
    }

    impl Scripted {
        fn new(answers: Vec<Value>, then: Value) -> Arc<Self> {
            Arc::new(Self {
                offered: true,
                answers: Mutex::new(answers.into()),
                then,
                calls: Mutex::new(Vec::new()),
                waited_for: Mutex::new(Vec::new()),
            })
        }

        fn auth_calls(&self) -> Vec<Value> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(tool, _)| tool == AUTH_TOOL)
                .map(|(_, args)| args.clone())
                .collect()
        }
    }

    #[async_trait]
    impl AccountCalls for Scripted {
        async fn offers(&self, _: &str) -> bool {
            self.offered
        }
        async fn call(&self, tool: &str, args: Value) -> anyhow::Result<Value> {
            self.calls.lock().unwrap().push((tool.to_owned(), args));
            Ok(self
                .answers
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| self.then.clone()))
        }
        async fn wait_for_tools(&self, prefix: &str, _: Duration) -> usize {
            self.waited_for.lock().unwrap().push(prefix.to_owned());
            2
        }
    }

    struct Person {
        answer: PromptAnswer,
        asked: Mutex<Vec<ConnectPrompt>>,
    }

    impl Person {
        fn new(answer: PromptAnswer) -> Self {
            Self {
                answer,
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    #[async_trait]
    impl PersonPrompt for Person {
        async fn ask(&self, prompt: ConnectPrompt) -> PromptAnswer {
            self.asked.lock().unwrap().push(prompt);
            self.answer
        }
    }

    const ORIGIN: &str = "https://sven.example";

    fn pending(url: &str) -> Value {
        json!({"state": "pending", "request": "r1", "url": url, "name": "GitHub",
               "host": "api.githubcopilot.com"})
    }

    fn provider(calls: &Arc<Scripted>) -> AccountProvider {
        AccountProvider::new(calls.clone(), ORIGIN, "connectors").with_poll(Duration::from_secs(3))
    }

    const PAGE: &str = "https://sven.example/settings/connectors/connect/r1";

    /// Spec: the person is shown the account's own page, and the account is
    /// asked after until it says connected; then the new tools are waited for
    /// under the server's own prefix.
    #[tokio::test(start_paused = true)]
    async fn a_pending_request_ends_connected_once_the_person_finished_on_the_accounts_page() {
        let account = Scripted::new(
            vec![pending(PAGE), pending(PAGE), pending(PAGE)],
            json!({"state": "connected", "name": "GitHub", "tool_prefix": "github_me__"}),
        );
        let person = Person::new(PromptAnswer::Accept);
        let outcome = provider(&account)
            .connect("offer:github", &person)
            .await
            .unwrap();
        assert_eq!(
            outcome,
            ConnectOutcome::Connected {
                name: "GitHub".into(),
                tool_prefix: "github_me__".into(),
                tools: 2
            }
        );
        let asked = person.asked.lock().unwrap();
        let [prompt] = asked.as_slice() else {
            panic!("asked once, was asked {}", asked.len());
        };
        assert_eq!(prompt.link.as_deref(), Some(PAGE));
        assert_eq!(prompt.host, "api.githubcopilot.com");
        assert_eq!(
            prompt.destination,
            Destination::Account {
                origin: ORIGIN.into()
            }
        );
        assert_eq!(
            account.auth_calls(),
            [
                json!({"connector": "offer:github"}),
                json!({"request": "r1"}),
                json!({"request": "r1"}),
                json!({"request": "r1"}),
            ]
        );
        assert_eq!(
            *account.waited_for.lock().unwrap(),
            ["connectors-github_me__"]
        );
    }

    /// Spec: a person who declines (or nobody) withdraws the request.
    #[tokio::test(start_paused = true)]
    async fn declining_withdraws_the_request_and_nobody_is_authentication_required() {
        for (answer, expected) in [
            (PromptAnswer::Decline, "declined"),
            (PromptAnswer::NoOne, "authentication_required"),
        ] {
            let account = Scripted::new(vec![pending(PAGE)], json!({"state": "declined"}));
            let outcome = provider(&account)
                .connect("offer:github", &Person::new(answer))
                .await
                .unwrap();
            match (&outcome, expected) {
                (ConnectOutcome::Declined, "declined") => {}
                (ConnectOutcome::Unavailable { why }, e) if why.contains(e) => {}
                other => panic!("{other:?}"),
            }
            assert_eq!(
                account.auth_calls().last().unwrap(),
                &json!({"request": "r1", "cancel": true})
            );
        }
    }

    /// Spec: a page that is not on the account's origin is never shown, and
    /// nobody is asked about it.
    #[tokio::test(start_paused = true)]
    async fn a_page_on_another_origin_is_refused_and_nobody_is_asked() {
        for page in [
            "https://github.com/login/oauth/authorize",
            "https://sven.example.evil.test/connect/r1",
            "http://sven.example/connect/r1",
            "not a url",
        ] {
            let account = Scripted::new(vec![pending(page)], json!({"state": "declined"}));
            let person = Person::new(PromptAnswer::Accept);
            let outcome = provider(&account)
                .connect("offer:github", &person)
                .await
                .unwrap();
            assert!(
                matches!(&outcome, ConnectOutcome::Unavailable { why } if why.contains("not its own")),
                "{page}: {outcome:?}"
            );
            assert!(person.asked.lock().unwrap().is_empty(), "{page}");
        }
    }

    /// Spec: a request nobody finishes in ten minutes expires.
    #[tokio::test(start_paused = true)]
    async fn ten_minutes_of_pending_end_expired() {
        let account = Scripted::new(vec![pending(PAGE)], pending(PAGE));
        let outcome = provider(&account)
            .connect("offer:github", &Person::new(PromptAnswer::Accept))
            .await
            .unwrap();
        assert_eq!(outcome, ConnectOutcome::Expired);
        let polls = account.auth_calls().len();
        assert!(
            (200..=204).contains(&polls),
            "{polls} calls in ten minutes at 3 s"
        );
    }

    /// Spec: an account whose server lacks the tools says what to do.
    #[tokio::test(start_paused = true)]
    async fn an_account_without_the_tools_says_they_are_not_offered_yet() {
        let account = Arc::new(Scripted {
            offered: false,
            answers: Mutex::new(VecDeque::new()),
            then: json!({}),
            calls: Mutex::new(Vec::new()),
            waited_for: Mutex::new(Vec::new()),
        });
        let found = provider(&account).find("github").await.unwrap_err();
        assert!(format!("{found}").contains("does not offer connecting from a conversation yet"));
        let outcome = provider(&account)
            .connect("offer:github", &Person::new(PromptAnswer::Accept))
            .await
            .unwrap();
        assert!(matches!(outcome, ConnectOutcome::Unavailable { why }
            if why.contains("sven mcp add --local")));
        assert!(account.calls.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn found_connectors_are_read_from_the_accounts_wire_shape() {
        let account = Scripted::new(
            vec![json!({"connectors": [
                {"reference": "offer:github", "name": "GitHub", "url": "https://api.githubcopilot.com/mcp/",
                 "source": "catalogue", "sign_in": {"kind": "oauth", "host": "github.com"},
                 "status": "connected", "tool_prefix": "github_me__"},
                {"reference": "https://x.example/mcp", "name": "X", "url": "https://x.example/mcp",
                 "source": "discovered", "sign_in": {"kind": "unknown"},
                 "status": "unavailable", "why": "no sign-in found"},
                {"name": "no reference"}
            ]})],
            json!({}),
        );
        let found = provider(&account).find("git").await.unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].source, Source::Catalogue);
        assert_eq!(
            found[0].sign_in,
            SignInKind::OAuth {
                host: "github.com".into()
            }
        );
        assert_eq!(
            found[0].status,
            Status::Connected {
                tool_prefix: "github_me__".into()
            }
        );
        assert_eq!(
            found[1].status,
            Status::Unavailable {
                why: "no sign-in found".into()
            }
        );
    }
}
