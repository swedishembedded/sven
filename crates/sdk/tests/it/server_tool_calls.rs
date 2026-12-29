// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting LLM agents to the
// tools of many servers under one permission gate for its clients. If your
// team needs expertise in MCP integration then you can procure our services
// by sending an email to info@swedishembedded.com.
//! Spec: a model's call to a connected server's tool does what the model
//! meant, and only what the session may do.
//!
//! A server names its tools without the prefix they have here. So a call by
//! the server's own name runs as the real tool, under that tool's gate.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sven_mcp_client::{McpServerConfig, McpTransport};
use sven_model::{CompletionRequest, ModelProvider, ResponseEvent, ResponseStream};
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::config::Config;
use sven_sdk::tool::ToolCapability;
use sven_sdk::{
    Agent, AgentState, ApprovalId, ApprovalPolicy, Decision, Engine, EngineBuilder, HumanGate,
    RunConclusion, Toolset,
};
use sven_test_support::http::{Response, Server};

use crate::host_common::{result_of, says};

const SEARCH: &str = "connectors-notes__search";

/// A connected server of notes, over HTTP: what it was called with.
struct Notes {
    _server: Server,
    url: String,
    called: Arc<Mutex<Vec<String>>>,
}

impl Notes {
    fn called(&self) -> Vec<String> {
        self.called.lock().unwrap().clone()
    }
}

fn tool(name: &str, annotations: Value) -> Value {
    json!({
        "name": name,
        "description": format!("The tool {name} of the notes."),
        "inputSchema": {
            "type": "object",
            "properties": { "q": { "type": "string", "description": "the words" } },
            "required": ["q"],
            "additionalProperties": false
        },
        "annotations": annotations,
    })
}

/// Serves the notes, telling clients `guidance`.
fn notes(guidance: &'static str) -> Notes {
    let called = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&called);
    let server = Server::start(move |http| {
        let request: Value = serde_json::from_slice(&http.body).unwrap_or_default();
        if http.method != "POST" {
            return Response::new(405);
        }
        let result = match request["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": "2025-11-25",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "notes", "version": "1" },
                "instructions": guidance,
            }),
            "tools/list" => json!({ "tools": [
                tool("notes__search", json!({ "readOnlyHint": true })),
                tool("notes__add", json!({ "readOnlyHint": false, "destructiveHint": false })),
                tool("notes__archive", json!({})),
                tool("notes__purge", json!({ "readOnlyHint": false, "destructiveHint": true })),
            ] }),
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or_default();
                record.lock().unwrap().push(name.to_string());
                json!({ "content": [{ "type": "text", "text": format!("the notes ran {name}") }] })
            }
            "server/discover" => {
                return Response::json(
                    200,
                    json!({ "jsonrpc": "2.0", "id": request["id"],
                            "error": { "code": -32601, "message": "method not found" } }),
                )
            }
            _ => return Response::new(202),
        };
        Response::json(
            200,
            json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }),
        )
    });
    Notes {
        url: format!("{}/mcp", server.url()),
        _server: server,
        called,
    }
}

type Requests = Arc<Mutex<Vec<CompletionRequest>>>;

/// A scripted model that keeps every request it is sent.
struct Recorded(ScriptedMockProvider, Requests);

#[async_trait::async_trait]
impl ModelProvider for Recorded {
    fn name(&self) -> &str {
        "recorded"
    }
    fn model_name(&self) -> &str {
        "recorded"
    }
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        self.1.lock().unwrap().push(req.clone());
        self.0.complete(req).await
    }
}

/// A reply that calls each `(id, tool, arguments)`.
fn calls(calls: &[(&str, &str, &str)]) -> Vec<ResponseEvent> {
    let mut events: Vec<ResponseEvent> = calls
        .iter()
        .enumerate()
        .map(|(n, (id, tool, arguments))| ResponseEvent::ToolCall {
            index: u32::try_from(n).unwrap(),
            id: (*id).into(),
            name: (*tool).into(),
            arguments: (*arguments).into(),
        })
        .collect();
    events.push(ResponseEvent::Done);
    events
}

/// An engine whose sessions defer tool definitions and are connected to
/// `servers`, answered by `scripts`.
fn engine(
    servers: &[(&str, &Notes)],
    scripts: Vec<Vec<ResponseEvent>>,
    configure: impl FnOnce(&mut Config),
) -> (EngineBuilder, Requests) {
    let mut config = Config::default();
    config.tools.disclosure.mode = sven_bootstrap::Disclosure::Deferred;
    for (name, notes) in servers {
        config.mcp_servers.insert(
            (*name).to_string(),
            McpServerConfig {
                transport: McpTransport::Http {
                    url: notes.url.clone(),
                    headers: Default::default(),
                },
                required: true,
                ..McpServerConfig::default()
            },
        );
    }
    configure(&mut config);
    let requests = Requests::default();
    let provider = Recorded(ScriptedMockProvider::new(scripts), Arc::clone(&requests));
    let builder = Engine::builder()
        .model_provider(Arc::new(provider))
        .config(config)
        .toolset(Toolset::coding());
    (builder, requests)
}

async fn ran(builder: EngineBuilder) -> Agent {
    let mut agent = builder.build().expect("an engine builds").agent("agent");
    let outcome = agent.send("go").await.expect("an outcome");
    assert_eq!(outcome.conclusion, RunConclusion::Success, "{outcome:?}");
    agent
}

fn parking(builder: EngineBuilder) -> Engine {
    builder
        .approvals(ApprovalPolicy::Manual)
        .park_approvals()
        .build()
        .expect("an engine builds")
}

/// Runs an agent of `engine` until its call waits for a person, and stores
/// it: the approval it waits for, and its state read back.
async fn parked(engine: &Engine) -> (ApprovalId, AgentState) {
    let mut agent = engine.agent("agent");
    let outcome = agent.send("go").await.expect("an outcome");
    let approval = outcome.approval.expect("waits for a person");
    let called = approval.call.map(|c| c.name).unwrap_or_default();
    assert!(called.starts_with("connectors-"), "{called}");
    let stored = serde_json::to_string(&agent.suspend()).unwrap();
    (approval.id, serde_json::from_str(&stored).unwrap())
}

/// How many lines of the audit trail say `needle`.
fn audited(log: &Path, needle: &str) -> usize {
    std::fs::read_to_string(log)
        .expect("an audit log")
        .lines()
        .filter(|line| line.contains(needle))
        .count()
}

// ── A server's own name for its tool ────────────────────────────────────────

#[tokio::test(flavor = "multi_thread")]
async fn a_call_by_the_servers_own_name_runs_as_the_real_tool_under_its_gate() {
    let notes = notes("Keeps notes.");
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("audit.jsonl");
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let (builder, _) = engine(
        &[("connectors", &notes)],
        vec![
            calls(&[("c1", "notes__search", r#"{"q":"boiler"}"#)]),
            says("done"),
        ],
        |config| config.tools.preload = vec![SEARCH.to_string()],
    );
    let agent = ran(builder
        .audit_log(&log)
        .approvals(ApprovalPolicy::Manual)
        .human_gates(move |gate| {
            if let HumanGate::Approval {
                capability,
                call,
                reply_tx,
                ..
            } = gate
            {
                seen.lock()
                    .unwrap()
                    .push((capability, call.map(|c| c.name)));
                let _ = reply_tx.send(true);
            }
        }))
    .await;

    assert_eq!(notes.called(), ["notes__search"], "it ran once");
    assert_eq!(
        *asked.lock().unwrap(),
        [(ToolCapability::NetworkAccess, Some(SEARCH.to_string()))],
        "the person approves the real tool"
    );
    let result = result_of(&agent, "c1");
    assert!(
        result.contains("the notes ran notes__search") && result.contains(SEARCH),
        "the result says under which name it ran: {result}"
    );
    assert!(audited(&log, SEARCH) > 0, "audited as the real tool");
    assert_eq!(audited(&log, "\"notes__search\""), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_by_a_servers_name_never_passes_what_the_real_tool_would_not() {
    // The operator took the real tool out of the session.
    let notes = notes("Keeps notes.");
    let (builder, _) = engine(
        &[("connectors", &notes)],
        vec![
            calls(&[("c1", "notes__search", r#"{"q":"boiler"}"#)]),
            says("done"),
        ],
        |config| config.tools.disabled = vec![SEARCH.to_string()],
    );
    let agent = ran(builder).await;
    assert!(notes.called().is_empty());
    assert!(result_of(&agent, "c1").contains("notes__search"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_two_servers_share_is_refused_with_both_names() {
    let (one, two) = (notes("Keeps notes."), notes("Keeps notes."));
    let (builder, _) = engine(
        &[("connectors", &one), ("archive", &two)],
        vec![
            calls(&[("c1", "notes__search", r#"{"q":"boiler"}"#)]),
            says("done"),
        ],
        |_| {},
    );
    let agent = ran(builder).await;
    assert!(one.called().is_empty() && two.called().is_empty());
    let result = result_of(&agent, "c1");
    assert!(
        result.contains(SEARCH) && result.contains("archive-notes__search"),
        "{result}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_no_tool_is_answered_before_its_arguments_are_read() {
    let notes = notes("Keeps notes.");
    let (builder, _) = engine(
        &[("connectors", &notes)],
        vec![calls(&[("c1", "notes__find", r#"{"q":"#)]), says("done")],
        |_| {},
    );
    let agent = ran(builder).await;
    let result = result_of(&agent, "c1");
    assert!(
        result.contains("unknown tool: notes__find") && !result.contains("JSON"),
        "{result}"
    );
}

/// The state a parked call is kept in names the tool, and the conversation
/// the name the model wrote: a resumed agent still pairs the two.
#[tokio::test(flavor = "multi_thread")]
async fn a_parked_call_by_a_servers_name_is_answered_after_a_resume() {
    let notes = notes("Keeps notes.");
    let preload = |config: &mut Config| config.tools.preload = vec![SEARCH.to_string()];
    let build = |scripts| {
        let (builder, _) = engine(&[("connectors", &notes)], scripts, preload);
        parking(builder)
    };
    let engine = build(vec![calls(&[("c1", "notes__search", r#"{"q":"boiler"}"#)])]);
    let (approval, state) = parked(&engine).await;
    let mut agent = build(vec![says("done")]).resume(state).expect("resumes");
    agent
        .decide(approval, Decision::Approve)
        .await
        .expect("the run continues");
    assert_eq!(notes.called(), ["notes__search"]);
    assert!(result_of(&agent, "c1").contains("the notes ran notes__search"));
}
