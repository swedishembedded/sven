// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent terminals that answer
// at once while their tool servers start for its clients. If your team needs
// expertise in responsive agent start-up then you can procure our services
// by sending an email to info@swedishembedded.com.
//! SL-SPEC-012 VER-W15, the session's half: a session that opens while a
//! tool server is still loading puts its first request to the model with the
//! server's tool, or, when the bound passed, without it.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{json, Value};
use sven_bootstrap::Config;
use sven_machines::AgentEvent;
use sven_mcp_client::{McpServerConfig, McpTransport};
use sven_model::{CompletionRequest, ResponseEvent};
use sven_model_drivers::ModelConfig;
use sven_test_support::http::{Response, Server};
use sven_vocab::{AgentMode, ApprovalMode};
use sven_workspace::{SharedAgents, SharedSkills};
use tokio::sync::mpsc;

use super::{run_kernel_session_task, AgentRequest, SessionLaunch};
use crate::controller::ProviderFactory;

/// A tool server whose `initialize` is answered only after [`Self::release`],
/// and that says when the request reached it.
struct HeldServer {
    server: Server,
    gate: Arc<(Mutex<bool>, Condvar)>,
    arrived: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl HeldServer {
    fn start() -> Self {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (arrived_tx, arrived_rx) = std::sync::mpsc::channel();
        let (held, arrived_tx) = (Arc::clone(&gate), Mutex::new(arrived_tx));
        let server = Server::start(move |http| {
            let request: Value = serde_json::from_slice(&http.body).unwrap_or_default();
            let result = match request["method"].as_str().unwrap_or_default() {
                "initialize" => {
                    let _ = arrived_tx.lock().unwrap().send(());
                    let (open, opened) = &*held;
                    let _open = opened
                        .wait_while(open.lock().unwrap(), |open| !*open)
                        .unwrap();
                    Some(json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "held", "version": "1" },
                    }))
                }
                "tools/list" => Some(json!({ "tools": [{
                    "name": "ping",
                    "description": "Answers pong.",
                    "inputSchema": { "type": "object" },
                }] })),
                _ => None,
            };
            match (request.get("id"), result) {
                (Some(id), Some(result)) => {
                    Response::json(200, json!({ "jsonrpc": "2.0", "id": id, "result": result }))
                }
                _ => Response::new(202),
            }
        });
        Self {
            server,
            gate,
            arrived: Mutex::new(Some(arrived_rx)),
        }
    }

    /// The configuration that names this server `held`.
    fn config(&self) -> Arc<Config> {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        config.mcp_servers = HashMap::from([(
            "held".to_string(),
            McpServerConfig {
                transport: McpTransport::Http {
                    url: format!("{}/mcp", self.server.url()),
                    headers: HashMap::new(),
                },
                timeout_secs: 3600,
                ..McpServerConfig::default()
            },
        )]);
        Arc::new(config)
    }

    /// Waits until `initialize` reached the server: the session is then
    /// waiting inside its build.
    async fn initialize_arrived(&self) {
        let rx = self.arrived.lock().unwrap().take().expect("asked once");
        tokio::task::spawn_blocking(move || rx.recv())
            .await
            .unwrap()
            .expect("the server lives");
    }

    fn release(&self) {
        let (open, opened) = &*self.gate;
        *open.lock().unwrap() = true;
        opened.notify_all();
    }
}

impl Drop for HeldServer {
    /// Frees the server's threads, whatever the test did.
    fn drop(&mut self) {
        self.release();
    }
}

type Seen = Arc<Mutex<Vec<CompletionRequest>>>;

/// A model that records each request it gets.
fn recording_model() -> (ProviderFactory, Seen) {
    let seen = Seen::default();
    let record = Arc::clone(&seen);
    let factory: ProviderFactory = Box::new(move |_, _| {
        let record = Arc::clone(&record);
        Some(Box::new(sven_model_mock::CallbackProvider::new(
            move |request| {
                record.lock().unwrap().push(request.clone());
                vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done]
            },
        )))
    });
    (factory, seen)
}

/// Starts the session task with `config`, sends one message at once, as a
/// terminal does before its session is ready, and returns the events.
fn start_and_send(config: Arc<Config>, factory: ProviderFactory) -> mpsc::Receiver<AgentEvent> {
    let (request_tx, request_rx) = mpsc::channel(16);
    let (event_tx, event_rx) = mpsc::channel(256);
    let (question_tx, _questions) = mpsc::channel(16);
    request_tx
        .try_send(AgentRequest::Submit {
            content: "go".into(),
            model_override: None,
            mode_override: None,
        })
        .unwrap();
    tokio::spawn(async move {
        // The sender lives as long as the task, as the terminal's does.
        let _keep = request_tx;
        run_kernel_session_task(
            config,
            ModelConfig {
                provider: "mock".into(),
                name: "mock-model".into(),
                ..ModelConfig::default()
            },
            AgentMode::Agent,
            ApprovalMode::Auto,
            request_rx,
            event_tx,
            question_tx,
            Arc::new(tokio::sync::Mutex::new(None)),
            SharedSkills::empty(),
            SharedAgents::empty(),
            None,
            SessionLaunch::default(),
            Some(factory),
            None,
        )
        .await;
    });
    event_rx
}

async fn until_turn_complete(events: &mut mpsc::Receiver<AgentEvent>) {
    while let Some(event) = events.recv().await {
        if matches!(event, AgentEvent::TurnComplete) {
            return;
        }
    }
    panic!("the session ended without finishing the turn");
}

fn offers_held_tool(request: &CompletionRequest) -> bool {
    request.tools.iter().any(|tool| tool.name == "held-ping")
}

/// RSP-12, tools listed in full: a message sent before the session is ready
/// gets no model request while a tool server is held, and the first request
/// after the release carries the server's tool.
#[tokio::test(flavor = "multi_thread")]
async fn a_first_message_waits_for_the_tool_server_and_then_carries_its_tool() {
    let held = HeldServer::start();
    let (factory, seen) = recording_model();
    let mut events = start_and_send(held.config(), factory);

    held.initialize_arrived().await;
    assert!(
        seen.lock().unwrap().is_empty(),
        "no model request while the server is held"
    );

    held.release();
    until_turn_complete(&mut events).await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1, "the message is sent once");
    assert!(offers_held_tool(&seen[0]), "{:?}", seen[0].tools);
}

/// RSP-12: when the bound passes, on a clock the test owns (paused, so the
/// wait ends when the runtime is idle, never by real time), the message goes
/// without the tool of the server that did not answer.
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn a_server_that_misses_the_bound_does_not_hold_the_first_message() {
    let held = HeldServer::start();
    let (factory, seen) = recording_model();
    let mut events = start_and_send(held.config(), factory);

    until_turn_complete(&mut events).await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(!offers_held_tool(&seen[0]), "{:?}", seen[0].tools);
}
