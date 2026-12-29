// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agents that answer at once
// instead of loading their tools while a person waits, for its clients. If
// your team needs expertise in responsive agent hosting then you can procure
// our services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-012 RSP-12, RSP-13, VER-W16): the host opens a conversation's
//! session when it learns of the conversation, on a worker task; the first
//! message waits for that opening and never starts a second one; a failed
//! opening answers the first message with its reason and a later message
//! opens again. With tools disclosed on request the session opens at once and
//! the discovery tool waits for the tool servers.
//!
//! A stand-in tool server holds its tool list until the test releases it, so
//! no test waits for a time: each waits for what it proves.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use super::*;

/// A tool server whose first `tools/list` is held until [`Self::release`].
struct HeldServer {
    /// Dropping it releases the server; first, so the server never outlives
    /// a request it holds.
    release: Option<std::sync::mpsc::Sender<()>>,
    listing: Option<std::sync::mpsc::Receiver<()>>,
    initialized: Arc<AtomicUsize>,
    url: String,
    _server: Server,
}

impl HeldServer {
    /// A server that serves the tools `names`.
    fn start(names: &[&str]) -> Self {
        Self::telling(names, "")
    }

    /// One that also says `guidance` about using it.
    fn telling(names: &[&str], guidance: &str) -> Self {
        let guidance = guidance.to_string();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let (held, listing) = std::sync::mpsc::channel::<()>();
        let (gate, held) = (Mutex::new(gate), Mutex::new(held));
        let initialized = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&initialized);
        let tools: Vec<serde_json::Value> = names
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "description": "Answers pong.",
                    "inputSchema": { "type": "object" },
                })
            })
            .collect();
        let server = Server::start(move |http| {
            let request: serde_json::Value = serde_json::from_slice(&http.body).unwrap_or_default();
            let result = match request["method"].as_str() {
                Some("initialize") => {
                    counted.fetch_add(1, Ordering::SeqCst);
                    Some(serde_json::json!({
                        "protocolVersion": request["params"]["protocolVersion"],
                        "capabilities": { "tools": {} },
                        "instructions": guidance,
                        "serverInfo": { "name": "held", "version": "1" },
                    }))
                }
                Some("tools/list") => {
                    let _ = held.lock().expect("not poisoned").send(());
                    // Returns at once for every request after the release.
                    let _ = gate.lock().expect("not poisoned").recv();
                    Some(serde_json::json!({ "tools": tools }))
                }
                _ => None,
            };
            match (http.method == "POST", request.get("id").cloned(), result) {
                (true, Some(id), result) => {
                    let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": id });
                    match result {
                        Some(result) => body["result"] = result,
                        None => {
                            body["error"] =
                                serde_json::json!({ "code": -32601, "message": "unknown" });
                        }
                    }
                    Response::json(200, body)
                }
                (true, None, _) => Response::new(202),
                (false, _, _) => Response::new(405),
            }
        });
        let url = format!("{}/mcp", server.url());
        Self {
            release: Some(release),
            listing: Some(listing),
            initialized,
            url,
            _server: server,
        }
    }

    /// Waits until the server holds a tool list: the session that connects to
    /// it is waiting on it.
    async fn reached(&mut self) {
        let listing = self.listing.take().expect("waited for once");
        tokio::task::spawn_blocking(move || listing.recv())
            .await
            .expect("the wait ran")
            .expect("the server is alive");
    }

    fn release(&mut self) {
        self.release = None;
    }

    /// How many times a session connected to it.
    fn connections(&self) -> usize {
        self.initialized.load(Ordering::SeqCst)
    }
}

fn new_session() -> SessionCommand {
    SessionCommand::Open {
        history: Vec::new(),
        replace: false,
        reply_language: None,
    }
}

fn message(text: &str, answer: &str) -> answers::Input {
    answers::Input {
        text: text.into(),
        answer_id: Some(answer.into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        trace: None,
        invoke: None,
    }
}

fn is_running(upload: &Upload) -> bool {
    matches!(
        upload,
        Upload::Event(event) if matches!(
            **event,
            ControlEvent::SessionState { state: SessionState::Running, .. }
        )
    )
}

/// The errors a session told the server, from what it uploaded so far.
fn errors(uploaded: &mut mpsc::Receiver<Upload>) -> Vec<String> {
    let mut told = Vec::new();
    while let Ok(upload) = uploaded.try_recv() {
        if let Upload::Event(event) = upload {
            if let ControlEvent::Session {
                event: AgentEvent::Error(reason),
                ..
            } = *event
            {
                told.push(reason);
            }
        }
    }
    told
}

/// Forwards the session's events until the turn ends.
async fn until_turn_ends(actor: &mut SessionActor) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let event = tokio::time::timeout_at(deadline, actor.events_rx.recv())
            .await
            .expect("the turn ends in time")
            .expect("the session is alive");
        let over = matches!(event, AgentEvent::TurnComplete);
        actor.forward(event).await;
        if over {
            return;
        }
    }
}

#[tokio::test]
async fn new_session_starts_the_opening_and_the_first_message_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = HeldServer::start(&["ping"]);
    let (mut actor, mut uploaded) =
        uploading_session(dir.path(), listed_in_full(&held.url), 15_000);
    actor.scripted_model = Some(mock_model());

    // The conversation is announced: its session opens now, with no message.
    actor.handle(new_session()).await;
    assert!(actor.is_opening());
    assert!(actor.controller.is_none());
    held.reached().await;
    assert_eq!(held.connections(), 1);

    // The first message is taken, and waits for that opening.
    let mut handling = Box::pin(actor.handle(SessionCommand::Input(message("hello", "a"))));
    loop {
        tokio::select! {
            () = &mut handling => panic!("answered while the tool server was held"),
            upload = uploaded.recv() => {
                if upload.as_ref().is_some_and(is_running) {
                    break;
                }
            }
        }
    }
    assert!(futures::poll!(handling.as_mut()).is_pending());
    held.release();
    handling.await;
    until_turn_ends(&mut actor).await;

    assert!(actor.controller.is_some());
    assert_eq!(held.connections(), 1, "the session opened once");
}

#[tokio::test]
async fn a_failed_opening_answers_the_first_message_and_a_later_one_opens_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut actor, mut uploaded) = uploading_session(dir.path(), mock_config(), 0);
    actor.scripted_model = Some(ModelConfig {
        provider: "no-such-provider".into(),
        name: "none".into(),
        ..ModelConfig::default()
    });

    actor.handle(new_session()).await;
    assert!(actor.is_opening());

    actor.take(message("first", "a")).await;
    assert!(actor.controller.is_none());
    assert!(!actor.is_opening(), "the failed opening is over");
    let told = errors(&mut uploaded);
    assert_eq!(
        told.len(),
        1,
        "the first message is answered with the reason"
    );
    assert!(!told[0].is_empty());

    actor.scripted_model = Some(mock_model());
    actor.take(message("second", "b")).await;
    assert!(actor.controller.is_some(), "a later message opens it again");
    assert!(errors(&mut uploaded).is_empty());
}

#[tokio::test]
async fn a_replaced_conversation_drops_the_opening_made_on_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let (mut actor, _uploaded) = uploading_session(dir.path(), mock_config(), 0);
    actor.scripted_model = Some(mock_model());
    actor.handle(new_session()).await;
    assert!(actor.is_opening());

    actor
        .handle(SessionCommand::Open {
            history: Vec::new(),
            replace: true,
            reply_language: None,
        })
        .await;

    // Replaced, the conversation is opening again, on its new history.
    assert!(actor.is_opening());
    assert!(actor.controller.is_none());
}

/// Tools disclosed on request (SL-SPEC-012 RSP-12): the session opens while a
/// tool server is held; the discovery tool answers after the release, with the
/// server's tool, and is described the same before and after.
#[tokio::test]
async fn the_discovery_tool_waits_for_the_tool_servers_and_is_described_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = HeldServer::start(&["ping"]);
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);

    let controller = actor.open_controller(mock_model()).await.expect("opens");
    held.reached().await;
    let registry = controller.tool_registry();
    assert!(registry.get(PING).is_none(), "the server is still held");
    let discovery = registry
        .get(sven_bootstrap::DISCOVERY_TOOL)
        .expect("tools are disclosed on request");
    let before = discovery.description().to_string();

    let call = sven_tool_api::ToolCall {
        id: "1".into(),
        name: sven_bootstrap::DISCOVERY_TOOL.into(),
        args: serde_json::json!({"action": "search", "query": "ping"}),
    };
    let mut searching = Box::pin(discovery.execute(&call));
    assert!(futures::poll!(searching.as_mut()).is_pending());
    held.release();
    let answer = searching.await;

    assert!(!answer.is_error, "{}", answer.content);
    assert!(answer.content.contains(PING), "{}", answer.content);
    assert_eq!(discovery.description(), before);
}

/// The prompt never names a tool the session does not have: a hosted session
/// opened while its server is held, and so without the server's tools, says
/// nothing of the move offer, which is made of two of them.
#[tokio::test]
async fn a_hosted_session_opened_while_its_server_is_held_names_no_move_tool() {
    let dir = tempfile::tempdir().unwrap();
    let held = HeldServer::start(&["sven_places", "sven_suggest_move"]);
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);
    Arc::get_mut(&mut actor.context)
        .expect("the actor's context")
        .hosted = true;

    let controller = actor.open_controller(mock_model()).await.expect("opens");

    let prompt = controller
        .history()
        .iter()
        .filter(|m| m.role == sven_model::Role::System)
        .filter_map(|m| m.as_text().map(str::to_string))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!prompt.contains("sven_suggest_move"), "{prompt}");
    assert!(!prompt.contains("sven_places"), "{prompt}");
}

/// RSP-12: a call of a tool that is not loaded yet waits for the servers. The
/// call of the server's tool, made while the server is held, is answered after
/// the release, by the tool.
#[tokio::test]
async fn a_call_of_a_server_tool_made_while_the_server_is_held_runs_after_the_release() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = HeldServer::start(&["ping"]);
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);
    let controller = actor.open_controller(mock_model()).await.expect("opens");
    held.reached().await;
    let registry = controller.tool_registry();
    assert!(registry.get(PING).is_none(), "the server is still held");

    let mut waiting = Box::pin(registry.settle_for(PING));
    assert!(futures::poll!(waiting.as_mut()).is_pending());
    held.release();
    waiting.await.expect("the servers settled");

    assert!(registry.get(PING).is_some(), "the tool joined the registry");
}

/// A name no server offers is refused as before: the wait ends with the
/// servers, and the registry still does not hold it.
#[tokio::test]
async fn a_call_of_a_name_no_server_offers_is_unknown_after_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = HeldServer::start(&["ping"]);
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);
    let controller = actor.open_controller(mock_model()).await.expect("opens");
    held.reached().await;
    let registry = controller.tool_registry();

    held.release();
    registry
        .settle_for("connectors-nothing")
        .await
        .expect("settled");

    assert!(registry.get("connectors-nothing").is_none());
    let call = sven_tool_api::ToolCall {
        id: "1".into(),
        name: "connectors-nothing".into(),
        args: serde_json::json!({}),
    };
    let answer = registry.execute(&call).await;
    assert!(answer.is_error && answer.content.contains("unknown tool"));
}

/// The move offer's tools are pinned when the servers settled and serve them,
/// for a session that opened without them; the prompt, fixed at the build,
/// still names none.
#[tokio::test]
async fn the_move_offer_tools_are_pinned_when_the_servers_settle() {
    let dir = tempfile::tempdir().unwrap();
    let mut held = HeldServer::start(&["sven_places", "sven_suggest_move"]);
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);
    Arc::get_mut(&mut actor.context)
        .expect("the actor's context")
        .hosted = true;
    let controller = actor.open_controller(mock_model()).await.expect("opens");
    held.reached().await;
    let registry = controller.tool_registry();
    let places = "connectors-sven_places";
    let suggest = "connectors-sven_suggest_move";
    assert!(registry.get(suggest).is_none(), "the server is still held");

    held.release();
    registry.settle_for(suggest).await.expect("settled");
    // The pin follows the settle on its own task; wait for its outcome.
    let catalog = registry.catalog();
    let pinned = |name: &str| catalog.is_offered(name);
    while !(pinned(places) && pinned(suggest)) {
        tokio::task::yield_now().await;
    }
}

/// The tools that a server's guidance names are loaded when the servers
/// settled, for a session that opened without them, and beside the move
/// offer's; a tool that the guidance does not name is left to discovery.
#[tokio::test]
async fn the_tools_a_servers_guidance_names_are_loaded_when_the_servers_settle() {
    let dir = tempfile::tempdir().unwrap();
    let served = ["find", "drop", "sven_places", "sven_suggest_move"];
    let mut held = HeldServer::telling(&served, "Keeps notes. To look one up, call find.");
    let mut actor = idle_session(dir.path(), connectors_config(&held.url), 15_000);
    Arc::get_mut(&mut actor.context)
        .expect("the actor's context")
        .hosted = true;
    let controller = actor.open_controller(mock_model()).await.expect("opens");
    held.reached().await;
    let registry = controller.tool_registry();

    held.release();
    let suggest = "connectors-sven_suggest_move";
    registry.settle_for(suggest).await.expect("settled");
    // The pin follows the settle on its own task; wait for its outcome.
    let catalog = registry.catalog();
    while !catalog.is_offered(suggest) {
        tokio::task::yield_now().await;
    }
    assert!(catalog.is_offered("connectors-find"));
    assert!(!catalog.is_offered("connectors-drop"));
}
