// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for letting an agent follow a plan
// inside the conversation a person works in, for its clients. If your team
// needs expertise in remotely driven agent sessions then you can procure our
// services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-014 sections 8.2, 9.4, 12.4, 14, 9.5): a host runs a loop
//! whose steps take their turns on the conversation's own session. Each
//! prompt of the loop is a host message with an origin that names the run,
//! the step and the kind of prompt; a valid `report` call settles a step; a
//! `blocked` report rests the loop Blocked until a person decides; the plan
//! is in the journal with each accepted revision; and a conversation has one
//! driver at a time.

use super::*;

use serde_json::json;
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, Role};
use sven_vocab::loop_plan::{MessageOrigin, PromptKind, VerdictStatus};
use sven_vocab::Resolution;

pub(super) const FLOW: &str = r#"api_version: "2"
name: two-steps
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
workflow:
  - name: one
    task: "Do the first thing."
  - name: two
    task: "Do the second thing."
"#;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Do the first thing"
    tool_calls:
      - id: c1
        tool: loop
        args: { action: report, status: done, evidence: "the first thing is done" }
    after_tool_reply: "one done"
  - match_type: contains
    pattern: "Do the second thing"
    tool_calls:
      - id: c2
        tool: loop
        args: { action: report, status: done, evidence: "the second thing is done" }
    after_tool_reply: "two done"
"#;

/// The same, with the first step reporting that it is blocked.
pub(super) const BLOCKED_REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Do the first thing"
    tool_calls:
      - id: c1
        tool: loop
        args: { action: report, status: blocked, obstacle: "the repository is private" }
    after_tool_reply: "blocked"
  - match_type: contains
    pattern: "Do the second thing"
    tool_calls:
      - id: c2
        tool: loop
        args: { action: report, status: done, evidence: "the second thing is done" }
    after_tool_reply: "two done"
"#;

fn digest(text: &str) -> String {
    sven_sdk::harness_edit::revision_digest(&sven_sdk::parse_revision(text).unwrap())
}

fn command(session: Uuid, request: &str, against: LoopState, action: LoopAction) -> SessionCommand {
    SessionCommand::Loop(LoopCommand {
        session_id: session,
        request_id: request.into(),
        against,
        action,
    })
}

pub(super) fn start(session: Uuid) -> SessionCommand {
    command(
        session,
        "r1",
        LoopState::default(),
        LoopAction::Start {
            revision: FLOW.into(),
            digest: Some(digest(FLOW)),
            inputs: json!({}),
            thread: "main".into(),
        },
    )
}

/// The loop's prompts the journal holds, as (step, kind).
pub(super) fn prompts(entries: &[sven_journal::Entry]) -> Vec<(String, PromptKind)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::Message {
                role: Role::Host,
                origin: Some(MessageOrigin::Loop { step, prompt, .. }),
                ..
            } => Some((step.clone(), *prompt)),
            _ => None,
        })
        .collect()
}

pub(super) fn verdicts(entries: &[sven_journal::Entry]) -> Vec<(String, VerdictStatus)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::LoopVerdict { step, status, .. } => Some((step.clone(), *status)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_loop_of_the_conversation_takes_its_turns_in_the_conversation_and_is_journaled() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();

    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert_eq!(
        prompts(&entries),
        [
            ("one".to_string(), PromptKind::Step),
            ("two".to_string(), PromptKind::Step)
        ],
        "each prompt is a host message that names its step and kind"
    );
    assert_eq!(
        verdicts(&entries),
        [
            ("one".to_string(), VerdictStatus::Done),
            ("two".to_string(), VerdictStatus::Done)
        ]
    );
    // The plan is in the journal, with its outline, before the run starts.
    let accepted = entries
        .iter()
        .position(|e| {
            matches!(&e.body, Body::LoopRevisionAccepted { outline: Some(o), .. }
            if o.steps.iter().map(|s| s.name.as_str()).collect::<Vec<_>>() == ["one", "two"])
        })
        .expect("the accepted revision with its outline");
    let started = entries
        .iter()
        .position(|e| matches!(e.body, Body::RunStarted { .. }))
        .unwrap();
    assert!(accepted < started);
}

#[tokio::test]
async fn a_blocked_loop_rests_until_a_person_decides_and_a_conversation_has_one_driver() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), BLOCKED_REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id)).await.unwrap();
    let entries = journal_until(&root, id, |e| {
        verdicts(e).contains(&("one".to_string(), VerdictStatus::Blocked))
    })
    .await;
    assert!(ended(&entries).is_empty(), "a Blocked loop has not ended");
    let obstacle = entries.iter().find_map(|e| match &e.body {
        Body::LoopVerdict { obstacle, .. } => Some(obstacle.clone()),
        _ => None,
    });
    assert_eq!(obstacle.as_deref(), Some("the repository is private"));

    // While the loop drives the conversation, a goal is refused (DRV-2).
    commands
        .send(SessionCommand::Input(answers::Input {
            text: "/goal make everything better".into(),
            answer_id: Some("g".into()),
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            trace: None,
            invoke: None,
        }))
        .await
        .unwrap();
    // A person's decision: mark the step done by hand; the loop goes on.
    // It names the run and the step the run rests at, as the journal says.
    let state = LoopState {
        run: entries.iter().rev().find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        }),
        step: entries.iter().rev().find_map(|e| match &e.body {
            Body::StepStarted { step, .. } => Some(step.clone()),
            _ => None,
        }),
        ..LoopState::default()
    };
    commands
        .send(command(
            id,
            "r2",
            state,
            LoopAction::Resolve {
                task: "one".into(),
                decision: Resolution::Done,
                by: Some("alice".into()),
            },
        ))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e.body, Body::GoalSet { .. })),
        "no goal was set while a loop drove the conversation"
    );
    assert_eq!(
        prompts(&entries),
        [
            ("one".to_string(), PromptKind::Step),
            ("two".to_string(), PromptKind::Step)
        ]
    );
}
