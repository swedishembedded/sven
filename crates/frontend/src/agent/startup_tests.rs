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
use sven_bootstrap::{Config, SettledProbe};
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
use sven_turn::server_instructions::SharedServerInstructions;

/// A tool server whose `initialize` is answered only after [`Self::release`],
/// and that says when the request reached it.
struct HeldServer {
    server: Server,
    gate: Arc<(Mutex<bool>, Condvar)>,
    arrived: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
}

impl HeldServer {
    fn start() -> Self {
        Self::guiding(None)
    }

    /// A held server that answers `initialize` with `guidance`, when given.
    fn guiding(guidance: Option<&'static str>) -> Self {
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
                    let mut answer = json!({
                        "protocolVersion": "2025-11-25",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "held", "version": "1" },
                    });
                    if let Some(guidance) = guidance {
                        answer["instructions"] = json!(guidance);
                    }
                    Some(answer)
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
    let (to, events) = start_session(config, factory, Vec::new(), SessionLaunch::default());
    to.try_send(AgentRequest::Submit {
        content: "go".into(),
        model_override: None,
        mode_override: None,
    })
    .unwrap();
    events
}

/// Starts the session task with `config` (and `history` loaded first) and
/// returns where to send messages and the events. The task lives as long as
/// the terminal's does: it keeps a sender of its own.
fn start_session(
    config: Arc<Config>,
    factory: ProviderFactory,
    history: Vec<sven_model::Message>,
    launch: SessionLaunch,
) -> (mpsc::Sender<AgentRequest>, mpsc::Receiver<AgentEvent>) {
    let (sender, events, _task) = launch_session(config, factory, history, launch, true);
    (sender, events)
}

/// As [`start_session`], and returns the task. With `keeps_open` false the
/// task ends when the returned sender is dropped, as a session that closes.
fn launch_session(
    config: Arc<Config>,
    factory: ProviderFactory,
    history: Vec<sven_model::Message>,
    launch: SessionLaunch,
    keeps_open: bool,
) -> (
    mpsc::Sender<AgentRequest>,
    mpsc::Receiver<AgentEvent>,
    tokio::task::JoinHandle<()>,
) {
    let (sender, request_rx) = mpsc::channel(16);
    if !history.is_empty() {
        sender.try_send(AgentRequest::LoadHistory(history)).unwrap();
    }
    let (event_tx, event_rx) = mpsc::channel(256);
    let (question_tx, _questions) = mpsc::channel(16);
    let keep = keeps_open.then(|| sender.clone());
    let task = tokio::spawn(async move {
        let _keep = keep;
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
            launch,
            Some(factory),
            None,
        )
        .await;
    });
    (sender, event_rx, task)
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

/// Names the server's tool `ping`, as a whole word.
const GUIDANCE: &str = "Call ping before you answer about the weather.";

/// How often the request shows the late server's guidance.
fn told(request: &CompletionRequest) -> usize {
    serde_json::to_string(&request.messages)
        .unwrap()
        .matches(GUIDANCE)
        .count()
}

/// Where in the request the guidance is: the index of the message.
fn told_at(request: &CompletionRequest) -> Option<usize> {
    request
        .messages
        .iter()
        .position(|m| serde_json::to_string(m).unwrap().contains(GUIDANCE))
}

/// The configuration of `held` with tools disclosed on request, as every
/// hosted session: the session does not wait for its tool servers.
fn deferred(held: &HeldServer) -> Arc<Config> {
    let mut config = (*held.config()).clone();
    config.tools.disclosure.mode = sven_bootstrap::Disclosure::Deferred;
    Arc::new(config)
}

/// The launch of a session that reads its guidance from `store` and tells
/// `probe` how its tool servers settle.
fn launched_with(store: &SharedServerInstructions, probe: &SettledProbe) -> SessionLaunch {
    SessionLaunch {
        server_instructions: Some(store.clone()),
        servers_settled: Some(probe.clone()),
        // The servers are waited for as long as the test holds them: only
        // its own release decides when one answers, on any machine.
        mcp_tools_wait_ms: Some(3_600_000),
        ..SessionLaunch::default()
    }
}

/// Sends `text` and waits for its turn to end.
async fn say(to: &mpsc::Sender<AgentRequest>, events: &mut mpsc::Receiver<AgentEvent>, text: &str) {
    to.send(AgentRequest::Submit {
        content: text.into(),
        model_override: None,
        mode_override: None,
    })
    .await
    .unwrap();
    until_turn_complete(events).await;
}

/// Returns once the session's store holds the guidance of `held`: from
/// then on, the next request is made with it.
async fn guidance_held(store: &SharedServerInstructions) {
    store
        .until(|servers| servers.iter().any(|s| s.text.contains(GUIDANCE)))
        .await;
}

/// A server that answers after the system prompt was built is described to
/// the model once, on the next request, and in the same place after that;
/// before it answers, no request names it. Through the real session: the
/// prompt built by bootstrap, the note put on by the turn executor.
#[tokio::test(flavor = "multi_thread")]
async fn guidance_of_a_server_that_answers_after_the_prompt_reaches_the_model_once() {
    let held = HeldServer::guiding(Some(GUIDANCE));
    let store = SharedServerInstructions::default();
    let (factory, seen) = recording_model();
    let (to, mut events) = start_session(
        deferred(&held),
        factory,
        Vec::new(),
        launched_with(&store, &SettledProbe::default()),
    );

    // The first message is answered while the server is still held.
    say(&to, &mut events, "go").await;
    held.initialize_arrived().await;
    assert_eq!(seen.lock().unwrap().len(), 1, "the session did not wait");
    assert_eq!(told(&seen.lock().unwrap()[0]), 0, "nothing to tell yet");

    held.release();
    guidance_held(&store).await;
    say(&to, &mut events, "and now").await;
    say(&to, &mut events, "and once more").await;

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(told(&seen[1]), 1, "told once, on the next request");
    assert_eq!(told(&seen[2]), 1, "not told again");
    assert_eq!(told_at(&seen[2]), told_at(&seen[1]), "kept where it was");
    // What was told is the request's, not the person's: no event of the
    // session carries it as a message of theirs.
    drop(seen);
    while let Ok(event) = events.try_recv() {
        assert!(!format!("{event:?}").contains(GUIDANCE), "{event:?}");
    }
}

/// A conversation closed and opened again with its history: its new session
/// tells the guidance exactly once in every request, by its prompt or by the
/// note, never twice and never not at all.
#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_opened_again_is_told_the_guidance_once() {
    let held = HeldServer::guiding(Some(GUIDANCE));
    held.release();
    let store = SharedServerInstructions::default();
    let history = vec![
        sven_model::Message::user("what is the weather"),
        sven_model::Message::assistant("I will look."),
    ];
    let (factory, seen) = recording_model();
    let (to, mut events) = start_session(
        deferred(&held),
        factory,
        history,
        launched_with(&store, &SettledProbe::default()),
    );
    guidance_held(&store).await;
    say(&to, &mut events, "and now").await;
    say(&to, &mut events, "and once more").await;
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    for request in seen.iter() {
        assert_eq!(told(request), 1, "told once: {:?}", request.messages);
    }
}

fn offered(request: &CompletionRequest) -> Vec<&str> {
    request
        .tools
        .iter()
        .map(|tool| tool.name.as_str())
        .collect()
}

/// A tool of a server that answered after the session started, and that its
/// guidance names, is offered from the next request, after every tool the
/// first request offered (the prefix the provider's cache holds stays one),
/// and the guidance is still told once. Nothing asked for the tool: the
/// session loads it when the servers answer.
#[tokio::test(flavor = "multi_thread")]
async fn the_tool_a_late_servers_guidance_names_is_offered_at_the_end_once_it_answers() {
    let held = HeldServer::guiding(Some(GUIDANCE));
    let store = SharedServerInstructions::default();
    let probe = SettledProbe::default();
    let (factory, seen) = recording_model();
    let (to, mut events) = start_session(
        deferred(&held),
        factory,
        Vec::new(),
        launched_with(&store, &probe),
    );

    say(&to, &mut events, "go").await;
    held.initialize_arrived().await;
    assert!(!offers_held_tool(&seen.lock().unwrap()[0]), "not yet there");

    held.release();
    assert!(probe.settled().await, "the servers settle with the session");
    guidance_held(&store).await;
    say(&to, &mut events, "and now").await;
    say(&to, &mut events, "and once more").await;

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(offers_held_tool(&seen[1]), "{:?}", offered(&seen[1]));
    assert!(offers_held_tool(&seen[2]), "{:?}", offered(&seen[2]));
    let first = offered(&seen[0]);
    assert_eq!(
        offered(&seen[1])[..first.len()],
        first[..],
        "what was offered stays the prefix of what is offered next"
    );
    assert_eq!(offered(&seen[1]).last(), Some(&"held-ping"));
    assert_eq!(told(&seen[1]), 1);
    assert_eq!(told(&seen[2]), 1);
}

/// A session that closes while a tool server never answers leaves nothing
/// behind: the background settle that waits for the server ends with the
/// session, and the barrier it holds is gone, which the probe says when it
/// happens, not by a pause.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_closes_while_a_server_is_held_leaves_no_settle_task_behind() {
    let held = HeldServer::start();
    let probe = SettledProbe::default();
    let (factory, _seen) = recording_model();
    let (to, _events, task) = launch_session(
        deferred(&held),
        factory,
        Vec::new(),
        launched_with(&SharedServerInstructions::default(), &probe),
        false,
    );

    // The background settle is now waiting on the server that holds.
    held.initialize_arrived().await;
    drop(to);
    task.await
        .expect("the session task ends when its sender is gone");

    probe.ended().await;
    assert!(!probe.settled().await, "it ended without settling");
}
