// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for scheduled automation that runs
// trusted commands and hands over their files without a model for its
// clients. If your team needs expertise in deterministic, model-free agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-003 EXE-3, EXE-5, CNV-1, CNV-2, VER-1): a loop whose plan
//! takes no model turn runs to completion over `sven rc` in a conversation
//! with no model chosen, hands over what it publishes, and asks no model
//! anything. A turn that needs a model, when none is chosen, is refused with
//! the reason; the conversation stays usable and a model chosen later is the
//! one it uses.

use super::*;

use std::sync::{Arc, Mutex};

use serde_json::json;
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::RunConclusion;
use sven_test_support::http::{Response, Server};

use super::loop_commands::{ended, journal_until};

/// Two command tasks and a publish step; no task asks a model.
const BUILD: &str = r#"api_version: "2"
name: build
execution: { limits: { model_turns: 1 } }
workflow:
  - name: build
    command: [sh, -c, 'echo built > report.md']
    publish: [report.md]
  - name: check
    command: [sh, -c, 'test -s report.md']
"#;

/// A model server that has nothing to answer: every request it gets is a
/// defect of the run under test (VER-1).
fn refusing_model_server() -> Server {
    Server::start(|_| Response::json(500, r#"{"error":"no model request is expected"}"#))
}

/// The server's artifact store: it answers every declared file as a version
/// of its path and keeps the declarations.
fn versions_server() -> (Server, Arc<Mutex<Vec<serde_json::Value>>>) {
    let declared = Arc::new(Mutex::new(Vec::new()));
    let record = Arc::clone(&declared);
    let server = Server::start(move |request| {
        let Ok(file) = serde_json::from_slice::<serde_json::Value>(&request.body) else {
            return Response::json(404, "{}");
        };
        let digest = file["sha256"].clone();
        record.lock().unwrap().push(file);
        Response::json(
            201,
            json!({
                "file": {"uri": "mcp-file://files/f-1"},
                "version": {"id": "v-1", "digest": {"value": digest}},
            })
            .to_string(),
        )
    });
    (server, declared)
}

/// A conversation with no model chosen, on a host whose model endpoint is
/// `models` and whose server is `versions`.
fn modelless_session(
    dir: &std::path::Path,
    models: &Server,
    versions: &Server,
) -> (
    SessionActor,
    mpsc::Receiver<Upload>,
    mpsc::Receiver<ControlEvent>,
) {
    let (uploads, sent) = mpsc::channel(UPLOAD_QUEUE);
    let (asks, asked) = mpsc::channel(8);
    let context = test_context(
        dir,
        uploads,
        asks,
        &format!("{}/api", versions.url()),
        models.url(),
    );
    let actor = SessionActor::new(Uuid::new_v4(), context, Arc::default());
    assert!(actor.model.is_none() && actor.scripted_model.is_none());
    (actor, sent, asked)
}

fn start_loop(session: Uuid, text: &str) -> SessionCommand {
    let digest = sven_sdk::harness_edit::revision_digest(&sven_sdk::parse_revision(text).unwrap());
    SessionCommand::Loop(LoopCommand {
        session_id: session,
        request_id: "r1".into(),
        against: LoopState::default(),
        action: LoopAction::Start {
            revision: text.into(),
            digest: Some(digest),
            inputs: json!({}),
            thread: "main".into(),
        },
    })
}

#[tokio::test]
async fn a_loop_that_takes_no_model_turn_runs_with_no_model_chosen_and_asks_no_model() {
    let dir = tempfile::tempdir().unwrap();
    let models = refusing_model_server();
    let (versions, declared) = versions_server();
    let (actor, _sent, _asked) = modelless_session(dir.path(), &models, &versions);
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start_loop(id, BUILD)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();

    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert!(
        models.requests().is_empty(),
        "no inference request: {:?}",
        models.requests()
    );
    let handed_over: Vec<_> = declared
        .lock()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(handed_over, ["report.md"]);
}

#[tokio::test]
async fn a_turn_with_no_model_chosen_is_refused_with_the_reason_and_the_conversation_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let models = refusing_model_server();
    let (versions, _) = versions_server();
    let (actor, mut sent, mut asked) = modelless_session(dir.path(), &models, &versions);
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(typed("Hello", "a", false)).await.unwrap();
    let seen = events_until_ended(&mut sent, &mut asked, &commands, |_| None, "a").await;
    let refusal = seen.iter().find_map(|(_, event)| match event {
        AgentEvent::Error(message) => Some(message.clone()),
        _ => None,
    });
    let refusal = refusal.expect("the turn is refused with an error");
    assert!(
        refusal.contains("no model") && refusal.contains("choose"),
        "the reason is plain: {refusal}"
    );

    // The conversation is usable: a loop that needs no model still runs.
    commands.send(start_loop(id, BUILD)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert!(models.requests().is_empty());
}

#[tokio::test]
async fn a_model_chosen_later_is_the_one_the_conversation_asks() {
    let dir = tempfile::tempdir().unwrap();
    let models = refusing_model_server();
    let (versions, _) = versions_server();
    let (mut actor, _sent, _asked) = modelless_session(dir.path(), &models, &versions);
    let refused = actor.model_config().expect_err("no model is chosen");
    assert!(format!("{refused:#}").contains("no model"));

    actor
        .handle(SessionCommand::Model("chosen-later".into()))
        .await;

    let config = actor.model_config().expect("a model is chosen");
    assert_eq!(config.name, "chosen-later");
    assert_eq!(config.base_url.as_deref(), Some(models.url().as_str()));
}

#[tokio::test]
async fn a_loop_step_that_needs_a_model_fails_its_run_without_asking_any_model() {
    const ASKS: &str = r#"api_version: "2"
name: asks
execution: { limits: { model_turns: 1 } }
workflow:
  - name: ask
    model_only: true
    task: "Name one word."
"#;
    let dir = tempfile::tempdir().unwrap();
    let models = refusing_model_server();
    let (versions, _) = versions_server();
    let (actor, _sent, _asked) = modelless_session(dir.path(), &models, &versions);
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start_loop(id, ASKS)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();

    assert_eq!(ended(&entries), [RunConclusion::Failed]);
    assert!(models.requests().is_empty());
}
