// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent ask a person
// to connect a tool server without the agent ever acting for them, for its
// clients. If your team needs expertise in consent flows for MCP connectors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! `connector_find` and `connector_auth`: an agent looks up an MCP connector
//! and asks the person to connect it.
//!
//! Both are thin over a [`ConnectorProvider`], which does the finding and,
//! only after the person said yes, the connecting. The person is asked
//! through the session's question channel (as `ask_question` asks): the
//! prompt is composed here from typed fields, never from model text, and no
//! approval mode, auto-accept setting or sub-agent answers it. With nobody to
//! ask, the call ends at once with `authentication_required`.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

use sven_hsm::ToolCapability;
use sven_mcp_client::connect::{
    ConnectOutcome, ConnectPrompt, ConnectorCandidate, ConnectorProvider, Destination,
    PersonPrompt, PromptAnswer, SignInKind, Source, Status,
};
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_vocab::{AgentMode, LinkToOpen, LINK_ACCEPT, LINK_DECLINE, NO_USER_ANSWER};

use crate::ask_question::{chosen_option, Question, QuestionRequest};

/// Longest query `connector_find` takes.
const MAX_QUERY_CHARS: usize = 200;
/// Longest reference `connector_auth` takes.
const MAX_REFERENCE_CHARS: usize = 2000;

/// Who the person is that a connection is put to.
#[derive(Clone)]
pub enum Person {
    /// A surface that shows the question and answers it.
    Asked(mpsc::Sender<QuestionRequest>),
    /// Nobody: every ask is answered [`PromptAnswer::NoOne`] at once.
    Nobody,
}

/// The person as one call asks them: its question is named for the call.
struct CallPerson<'a> {
    person: &'a Person,
    call_id: &'a str,
}

/// The sentence a person is asked, from the typed prompt.
fn question_text(prompt: &ConnectPrompt) -> String {
    let mut text = if prompt.service == prompt.host {
        format!("An agent asks to connect the MCP server {}.", prompt.host)
    } else {
        format!(
            "An agent asks to connect the MCP server {} (found as {}).",
            prompt.host, prompt.service
        )
    };
    if let Some(host) = &prompt.sign_in_host {
        text.push_str(&format!("\nIt signs you in on {host}."));
    }
    match &prompt.destination {
        Destination::ThisMachine { config_file } => text.push_str(&format!(
            "\nsven will add it to {} on this machine and open your browser to sign in.",
            config_file.display()
        )),
        Destination::Account { origin } => text.push_str(&format!(
            "\nIt will be added to your account on {origin}; you decide on this page:"
        )),
    }
    if let Some(link) = &prompt.link {
        text.push_str(&format!("\n{link}"));
    }
    text
}

#[async_trait]
impl PersonPrompt for CallPerson<'_> {
    async fn ask(&self, prompt: ConnectPrompt) -> PromptAnswer {
        let Person::Asked(questions) = self.person else {
            return PromptAnswer::NoOne;
        };
        let (answer_tx, answer_rx) = oneshot::channel();
        let request = QuestionRequest {
            id: format!("connector:{}", self.call_id),
            questions: vec![Question {
                prompt: question_text(&prompt),
                options: vec![LINK_ACCEPT.to_owned(), LINK_DECLINE.to_owned()],
                allow_multiple: false,
            }],
            link: prompt.link.map(|url| LinkToOpen { url }),
            answer_tx,
        };
        if questions.send(request).await.is_err() {
            return PromptAnswer::NoOne;
        }
        match answer_rx.await {
            Ok(answer) => match chosen_option(&answer) {
                LINK_ACCEPT => PromptAnswer::Accept,
                NO_USER_ANSWER => PromptAnswer::NoOne,
                _ => PromptAnswer::Decline,
            },
            // The asker withdrew the question: nothing was agreed to.
            Err(_) => PromptAnswer::Decline,
        }
    }

    /// A free-text question (nothing but "Other") that shows the sign-in page.
    /// It is dropped with this future, which withdraws it from the surface.
    async fn paste_address(&self, link: &str) -> Option<String> {
        let Person::Asked(questions) = self.person else {
            return None;
        };
        let (answer_tx, answer_rx) = oneshot::channel();
        let request = QuestionRequest {
            id: format!("connector-paste:{}", self.call_id),
            questions: vec![Question {
                prompt: paste_text(link),
                options: Vec::new(),
                allow_multiple: false,
            }],
            link: Some(LinkToOpen {
                url: link.to_owned(),
            }),
            answer_tx,
        };
        questions.send(request).await.ok()?;
        pasted_address(&answer_rx.await.ok()?)
    }
}

/// What a person is asked when their browser is elsewhere.
fn paste_text(link: &str) -> String {
    format!(
        "Is your browser on another machine? Open this page there and sign in:\n{link}\n\
         then paste the address it ends on (it starts with sven:// or http://127.0.0.1, and \
         the page may say it cannot be reached). If you sign in on this machine, do nothing."
    )
}

/// The address in a person's answer to [`paste_text`]: the dialog's "Other:"
/// answer or the answer as sent, when it is one word with a scheme; nothing
/// for a cancelled question or nobody's answer.
fn pasted_address(answer: &str) -> Option<String> {
    let text = chosen_option(answer).trim();
    let text = text.strip_prefix("Other:").unwrap_or(text).trim();
    (text.contains("://") && !text.contains(char::is_whitespace)).then(|| text.to_owned())
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Catalogue => "catalogue",
        Source::Account => "account",
        Source::Configured => "configured",
        Source::Discovered => "discovered",
    }
}

fn candidate_json(candidate: &ConnectorCandidate) -> Value {
    let sign_in = match &candidate.sign_in {
        SignInKind::OAuth { host } => json!({"kind": "oauth", "host": host}),
        SignInKind::None => json!({"kind": "none"}),
        SignInKind::Key => json!({"kind": "key"}),
        SignInKind::Unknown => json!({"kind": "unknown"}),
    };
    let mut found = json!({
        "reference": candidate.reference,
        "name": candidate.name,
        "url": candidate.url,
        "source": source_name(candidate.source),
        "sign_in": sign_in,
    });
    match &candidate.status {
        Status::Connected { tool_prefix } => {
            found["status"] = "connected".into();
            found["tool_prefix"] = tool_prefix.clone().into();
        }
        Status::Available => found["status"] = "available".into(),
        Status::Unavailable { why } => {
            found["status"] = "unavailable".into();
            found["why"] = why.clone().into();
        }
    }
    found
}

fn outcome_json(outcome: &ConnectOutcome) -> Value {
    match outcome {
        ConnectOutcome::Connected {
            name,
            tool_prefix,
            tools,
        } => {
            let message = if *tools == 0 {
                format!(
                    "{name} is connected; its tools appear shortly, named {tool_prefix}<tool>. \
                     Load them with the tools tool once they do."
                )
            } else {
                format!(
                    "{name} is connected with {tools} tools, named {tool_prefix}<tool>. \
                     Load the ones you need with the tools tool."
                )
            };
            json!({"state": "connected", "name": name, "tool_prefix": tool_prefix,
                   "tools": tools, "message": message})
        }
        ConnectOutcome::Declined => json!({
            "state": "declined",
            "message": "The person declined. Do not ask again unless they ask you to."
        }),
        ConnectOutcome::Expired => json!({
            "state": "expired",
            "message": "The person did not answer in time. Ask again only if they still want it."
        }),
        ConnectOutcome::Unavailable { why } => json!({"state": "unavailable", "message": why}),
    }
}

/// The string argument `key` of `call`, 1 to `max` characters.
fn text_argument<'a>(call: &'a ToolCall, key: &str, max: usize) -> Result<&'a str, String> {
    let text = call
        .args
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("'{key}' is required and is a string"))?
        .trim();
    if text.is_empty() || text.chars().count() > max {
        return Err(format!("'{key}' is 1 to {max} characters"));
    }
    Ok(text)
}

/// `connector_find`: servers an agent could ask the person to connect.
pub struct ConnectorFindTool {
    provider: Arc<dyn ConnectorProvider>,
}

impl ConnectorFindTool {
    #[must_use]
    pub fn new(provider: Arc<dyn ConnectorProvider>) -> Self {
        Self { provider }
    }
}

#[async_trait]
impl Tool for ConnectorFindTool {
    fn name(&self) -> &str {
        "connector_find"
    }

    fn summary(&self) -> &str {
        "Look up an MCP connector by name, host or https address, before asking the person to connect it."
    }

    fn description(&self) -> &str {
        "Look up MCP connectors by name, host or https address, and whether each is connected. \
         Read-only: nothing is connected and nobody is asked."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "A name, a host or an https address, 1 to 200 characters"
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }

    fn modes(&self) -> &[AgentMode] {
        &[AgentMode::Agent, AgentMode::Plan]
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let query = match text_argument(call, "query", MAX_QUERY_CHARS) {
            Ok(query) => query,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        match self.provider.find(query).await {
            Ok(found) => {
                let connectors: Vec<Value> = found.iter().map(candidate_json).collect();
                ToolOutput::ok(&call.id, json!({ "connectors": connectors }).to_string())
            }
            Err(e) => ToolOutput::err(&call.id, format!("{e:#}")),
        }
    }
}

/// `connector_auth`: asks the person to connect one server, then sees it
/// through.
pub struct ConnectorAuthTool {
    provider: Arc<dyn ConnectorProvider>,
    person: Person,
}

impl ConnectorAuthTool {
    #[must_use]
    pub fn new(provider: Arc<dyn ConnectorProvider>, person: Person) -> Self {
        Self { provider, person }
    }
}

#[async_trait]
impl Tool for ConnectorAuthTool {
    fn name(&self) -> &str {
        "connector_auth"
    }

    fn summary(&self) -> &str {
        "Ask the person to connect an MCP connector; only when they asked for it."
    }

    fn description(&self) -> &str {
        "Ask the person to connect an MCP connector (a reference from a lookup, or an https \
         address). Nothing is connected unless they accept; call it only when they asked for \
         it, and not again after a decline. The answer names its new tools' prefix."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "connector": {
                    "type": "string",
                    "description": "A reference from a connector lookup, or an https address"
                }
            },
            "required": ["connector"],
            "additionalProperties": false
        })
    }

    // Its own question is the consent, asked unconditionally through the
    // question channel, which no approval mode answers.
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }

    fn modes(&self) -> &[AgentMode] {
        &[AgentMode::Agent]
    }

    /// It asks the person answering the session.
    fn needs_session(&self) -> bool {
        true
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let reference = match text_argument(call, "connector", MAX_REFERENCE_CHARS) {
            Ok(reference) => reference,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let person = CallPerson {
            person: &self.person,
            call_id: &call.id,
        };
        match self.provider.connect(reference, &person).await {
            Ok(outcome) => ToolOutput::ok(&call.id, outcome_json(&outcome).to_string()),
            Err(e) => ToolOutput::err(&call.id, format!("{e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// A provider that finds one server and asks the person to connect it.
    struct Fake {
        link: Option<String>,
        asked: Mutex<usize>,
    }

    impl Fake {
        fn new(link: Option<&str>) -> Arc<Self> {
            Arc::new(Self {
                link: link.map(str::to_owned),
                asked: Mutex::new(0),
            })
        }
    }

    #[async_trait]
    impl ConnectorProvider for Fake {
        async fn find(&self, query: &str) -> anyhow::Result<Vec<ConnectorCandidate>> {
            anyhow::ensure!(query != "boom", "the lookup failed");
            Ok(vec![ConnectorCandidate {
                reference: "https://mcp.example.com/mcp".into(),
                name: "Example".into(),
                url: "https://mcp.example.com/mcp".into(),
                source: Source::Discovered,
                sign_in: SignInKind::OAuth {
                    host: "auth.example.com".into(),
                },
                status: Status::Available,
            }])
        }

        async fn connect(
            &self,
            _reference: &str,
            person: &dyn PersonPrompt,
        ) -> anyhow::Result<ConnectOutcome> {
            *self.asked.lock().unwrap() += 1;
            let answer = person
                .ask(ConnectPrompt {
                    service: "Example".into(),
                    host: "mcp.example.com".into(),
                    sign_in_host: Some("auth.example.com".into()),
                    destination: match &self.link {
                        Some(_) => Destination::Account {
                            origin: "https://sven.example".into(),
                        },
                        None => Destination::ThisMachine {
                            config_file: PathBuf::from("config/sven/config.yaml"),
                        },
                    },
                    link: self.link.clone(),
                })
                .await;
            Ok(match answer {
                PromptAnswer::Accept => ConnectOutcome::Connected {
                    name: "example".into(),
                    tool_prefix: "example-".into(),
                    tools: 3,
                },
                PromptAnswer::Decline => ConnectOutcome::Declined,
                PromptAnswer::NoOne => ConnectOutcome::Unavailable {
                    why: "authentication_required: nobody is here to approve".into(),
                },
            })
        }
    }

    fn call(args: Value) -> ToolCall {
        ToolCall {
            id: "call-1".into(),
            name: "connector_auth".into(),
            args,
        }
    }

    fn json_of(output: &ToolOutput) -> Value {
        assert!(!output.is_error, "{}", output.content);
        serde_json::from_str(&output.content).unwrap()
    }

    /// What a question showed: its options, its text and its link.
    type Asked = Vec<(Vec<String>, String, Option<LinkToOpen>)>;

    /// A person who answers every question with `answer` and keeps what was
    /// asked.
    fn person_answering(answer: &'static str) -> (Person, Arc<Mutex<Asked>>) {
        let (tx, mut rx) = mpsc::channel::<QuestionRequest>(4);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                let [question] = request.questions.as_slice() else {
                    panic!("one question expected");
                };
                seen.lock().unwrap().push((
                    question.options.clone(),
                    question.prompt.clone(),
                    request.link.clone(),
                ));
                let _ = request.answer_tx.send(answer.to_owned());
            }
        });
        (Person::Asked(tx), asked)
    }

    /// Spec: arguments are checked before anything happens.
    #[tokio::test]
    async fn malformed_arguments_are_refused_before_anything_is_looked_up_or_asked() {
        let provider = Fake::new(None);
        let find = ConnectorFindTool::new(provider.clone());
        let auth = ConnectorAuthTool::new(provider.clone(), Person::Nobody);
        for args in [
            json!({}),
            json!({"query": 3}),
            json!({"query": "  "}),
            json!({"query": "x".repeat(201)}),
        ] {
            assert!(find.execute(&call(args)).await.is_error);
        }
        for args in [json!({}), json!({"connector": ""}), json!({"connector": 7})] {
            assert!(auth.execute(&call(args)).await.is_error);
        }
        assert_eq!(*provider.asked.lock().unwrap(), 0);
        let found = json_of(&find.execute(&call(json!({"query": "example.com"}))).await);
        assert_eq!(
            found["connectors"][0]["sign_in"]["host"],
            "auth.example.com"
        );
        assert_eq!(found["connectors"][0]["status"], "available");
        assert!(find.execute(&call(json!({"query": "boom"}))).await.is_error);
    }

    /// Spec: the person is asked once, with the two fixed options and the
    /// page when there is one; only exactly `accept` connects.
    #[tokio::test]
    async fn the_person_is_asked_once_and_only_accept_connects() {
        for (answer, state) in [
            ("accept", "connected"),
            ("Q: Connect?\nA: accept", "connected"),
            ("decline", "declined"),
            ("Other: accept", "declined"),
            (
                "The user cancelled the question. Proceed with your best judgement.",
                "declined",
            ),
            (NO_USER_ANSWER, "unavailable"),
        ] {
            let (person, asked) = person_answering(answer);
            let tool = ConnectorAuthTool::new(Fake::new(Some("https://sven.example/c/1")), person);
            let out = json_of(
                &tool
                    .execute(&call(json!({"connector": "https://mcp.example.com/mcp"})))
                    .await,
            );
            assert_eq!(out["state"], state, "{answer}");
            let asked = asked.lock().unwrap();
            let [(options, prompt, link)] = asked.as_slice() else {
                panic!("exactly one question expected for {answer}");
            };
            assert_eq!(options, &["accept", "decline"]);
            assert_eq!(
                link.as_ref().map(|l| l.url.as_str()),
                Some("https://sven.example/c/1")
            );
            assert!(
                prompt.contains("mcp.example.com") && prompt.contains("https://sven.example/c/1")
            );
        }
        let (person, asked) = person_answering("accept");
        let tool = ConnectorAuthTool::new(Fake::new(None), person);
        tool.execute(&call(json!({"connector": "x"}))).await;
        let asked = asked.lock().unwrap();
        assert!(asked[0].2.is_none(), "no link without a page to open");
        assert!(asked[0].1.contains("config/sven/config.yaml"));
    }

    /// Spec: with nobody to ask, no question is sent and the call ends at
    /// once with `authentication_required`.
    #[tokio::test]
    async fn with_nobody_to_ask_the_call_ends_authentication_required() {
        let tool = ConnectorAuthTool::new(Fake::new(None), Person::Nobody);
        let out = json_of(&tool.execute(&call(json!({"connector": "x"}))).await);
        assert_eq!(out["state"], "unavailable");
        assert!(out["message"]
            .as_str()
            .unwrap()
            .contains("authentication_required"));
        // A question channel nobody reads from is the same as nobody.
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let tool = ConnectorAuthTool::new(Fake::new(None), Person::Asked(tx));
        let out = json_of(&tool.execute(&call(json!({"connector": "x"}))).await);
        assert_eq!(out["state"], "unavailable");
    }

    /// Spec: a person whose browser is elsewhere is asked a free-text
    /// question that shows the sign-in page; what they paste is an address,
    /// and a cancelled question or nobody's answer is none.
    #[tokio::test]
    async fn an_address_is_asked_for_as_free_text_with_the_page_and_read_from_the_answer() {
        for (answer, expected) in [
            (
                "Q: x\nA: Other: sven://sven.mcp/callback?code=1&state=2",
                Some("sven://sven.mcp/callback?code=1&state=2"),
            ),
            (
                "http://127.0.0.1:5598/callback?code=1&state=2",
                Some("http://127.0.0.1:5598/callback?code=1&state=2"),
            ),
            (
                "The user cancelled the question. Proceed with your best judgement.",
                None,
            ),
            (NO_USER_ANSWER, None),
            ("Other: not an address", None),
        ] {
            let (person, asked) = person_answering(answer);
            let pasted = CallPerson {
                person: &person,
                call_id: "c",
            }
            .paste_address("https://auth.example/authorize?state=2")
            .await;
            assert_eq!(pasted.as_deref(), expected, "{answer}");
            let asked = asked.lock().unwrap();
            let [(options, prompt, link)] = asked.as_slice() else {
                panic!("one question expected");
            };
            assert!(options.is_empty(), "free text only");
            assert!(prompt.contains("https://auth.example/authorize?state=2"));
            assert_eq!(
                link.as_ref().map(|l| l.url.as_str()),
                Some("https://auth.example/authorize?state=2")
            );
        }
        let nobody = CallPerson {
            person: &Person::Nobody,
            call_id: "c",
        };
        assert_eq!(nobody.paste_address("https://auth.example/x").await, None);
    }

    #[test]
    fn the_tools_are_deferred_summaries_within_the_limit() {
        let provider = Fake::new(None);
        let find = ConnectorFindTool::new(provider.clone());
        let auth = ConnectorAuthTool::new(provider, Person::Nobody);
        for tool in [&find as &dyn Tool, &auth] {
            assert!(
                tool.summary().chars().count() <= sven_tool_api::summary::SUMMARY_MAX_CHARS,
                "{}",
                tool.name()
            );
        }
        assert!(auth.needs_session() && !find.needs_session());
    }
}
