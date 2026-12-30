// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-002 PRO-1, PRO-4): a host runs a conversation's loop on the
//! server's commands. A request id has one effect; a command made against a
//! state that is not the current one, or a revision that does not compile or
//! is not the one its digest names, is refused with the current state; each
//! outcome is a journal entry; a run pauses, resumes and ends in the
//! conversation's journal.

use super::*;

mod approvals;
mod continuation;
mod conversation;
mod package;
mod pause_waiting;
mod records;
mod retry;
mod stop;
mod tool;
mod wire;

use serde_json::json;
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, CommandState, RunConclusion};

const GREET: &str = r#"api_version: "2"
name: greet
execution: { limits: { model_turns: 4 } }
workflow:
  - name: ask
    model_only: true
    task: "Name one word."
outputs:
  word: { type: string, value: "{{ tasks.ask.output }}" }
"#;

/// Its gate runs until the test creates `open` in the workspace, and says
/// it started by creating `started`.
const SLOW: &str = r#"api_version: "2"
name: slow
execution: { limits: { model_turns: 6 } }
gates:
  ready:
    command: [sh, -c, 'touch started; until [ -e open ]; do sleep 0.05; done']
    timeout: 600
workflow:
  - name: work
    task: "Work."
    verify: [ready]
"#;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Name one word"
    reply: "resilience"
  - match_type: contains
    pattern: "Work"
    reply: "done"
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

fn start(session: Uuid, request: &str, text: &str, digest: String) -> SessionCommand {
    command(
        session,
        request,
        LoopState::default(),
        LoopAction::Start {
            revision: text.into(),
            digest: Some(digest),
            inputs: json!({}),
            thread: "main".into(),
        },
    )
}

/// Each command outcome in the journal, as (request, accepted, state).
fn outcomes(entries: &[sven_journal::Entry]) -> Vec<(String, bool, Option<CommandState>)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::CommandAccepted {
                request_id, state, ..
            } if request_id.starts_with('r') => Some((request_id.clone(), true, state.clone())),
            Body::CommandRefused {
                request_id, state, ..
            } if request_id.starts_with('r') => Some((request_id.clone(), false, state.clone())),
            _ => None,
        })
        .collect()
}

/// Waits for the conversation's journal to satisfy `done`.
pub(super) async fn journal_until(
    root: &std::path::Path,
    conversation: Uuid,
    done: impl Fn(&[sven_journal::Entry]) -> bool,
) -> Vec<sven_journal::Entry> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let entries = sven_journal::read(root, &conversation.to_string()).unwrap_or_default();
        if done(&entries) {
            return entries;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the journal never got there: {:?}\nrefused: {:?}",
            entries.iter().map(|e| e.body.kind()).collect::<Vec<_>>(),
            entries
                .iter()
                .filter_map(|e| match &e.body {
                    Body::CommandRefused { reason, .. } => Some(reason.clone()),
                    Body::DiagnosticFlag { detail, .. } => Some(detail.clone()),
                    Body::Message {
                        content: sven_journal::Content::Inline { text },
                        ..
                    } => Some(format!("MSG {text}")),
                    b @ Body::ToolResult { .. } => Some(format!("{b:?}")),
                    _ => None,
                })
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

pub(super) fn ended(entries: &[sven_journal::Entry]) -> Vec<RunConclusion> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::RunEnded { conclusion, .. } => Some(*conclusion),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_request_id_starts_one_run_and_its_outcome_and_run_are_journaled() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(start(id, "r1", GREET, digest(GREET)))
        .await
        .unwrap();
    commands
        .send(start(id, "r1", GREET, digest(GREET)))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    // Nothing more is coming: a second outcome would be written before the
    // session takes the next command, answered here.
    commands.send(SessionCommand::ReportGoal).await.unwrap();
    task.abort();

    let seen = outcomes(&entries);
    assert_eq!(seen.len(), 1, "one outcome for one request id: {seen:?}");
    let (_, accepted, state) = &seen[0];
    assert!(accepted);
    let state = state.clone().unwrap();
    assert!(state.run.is_some(), "the outcome names the run it started");
    assert_eq!(state.revision_digest, Some(digest(GREET)));
    let starts = entries
        .iter()
        .filter(|e| matches!(e.body, Body::RunStarted { .. }))
        .count();
    assert_eq!(starts, 1, "one effect");
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
}

#[tokio::test]
async fn a_command_against_another_state_or_a_revision_that_is_not_its_own_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    let broken = "api_version: \"2\"\nname: broken\nworkflow: []\n";
    commands
        .send(start(id, "r1", GREET, "not-its-digest".into()))
        .await
        .unwrap();
    commands
        .send(start(id, "r2", broken, digest(broken)))
        .await
        .unwrap();
    commands
        .send(start(id, "r3", GREET, digest(GREET)))
        .await
        .unwrap();
    journal_until(&root, id, |e| !ended(e).is_empty()).await;
    let edit = |request: &str, against: String| {
        command(
            id,
            request,
            LoopState {
                revision_digest: Some(against),
                ..LoopState::default()
            },
            LoopAction::Edit {
                ops: vec![
                    json!({"op": "set", "path": "tasks.ask.task", "value": "Name two words."}),
                ],
            },
        )
    };
    commands.send(edit("r4", digest(GREET))).await.unwrap();
    // Made against the revision before the edit: stale.
    commands.send(edit("r5", digest(GREET))).await.unwrap();
    // Names a run that has ended.
    let run_of_r3 = |entries: &[sven_journal::Entry]| outcomes(entries)[2].2.clone().unwrap().run;
    let entries = journal_until(&root, id, |e| outcomes(e).len() == 5).await;
    commands
        .send(command(
            id,
            "r6",
            LoopState {
                run: run_of_r3(&entries),
                ..LoopState::default()
            },
            LoopAction::Cancel,
        ))
        .await
        .unwrap();
    // Names no run at all.
    commands
        .send(command(id, "r7", LoopState::default(), LoopAction::Pause))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| outcomes(e).len() == 7).await;
    task.abort();

    let seen = outcomes(&entries);
    let verdicts: Vec<(&str, bool)> = seen.iter().map(|(r, ok, _)| (r.as_str(), *ok)).collect();
    assert_eq!(
        verdicts,
        [
            ("r1", false),
            ("r2", false),
            ("r3", true),
            ("r4", true),
            ("r5", false),
            ("r6", false),
            ("r7", false)
        ]
    );
    let edited = seen[3].2.clone().unwrap().revision_digest.unwrap();
    assert_ne!(edited, digest(GREET), "the edit made a new revision");
    let refused = seen[4].2.clone().unwrap();
    assert_eq!(
        refused.revision_digest,
        Some(edited),
        "a stale command is refused with the current state"
    );
    assert_eq!(seen[5].2.clone().unwrap().run, None, "no run is current");
    let reasons: Vec<String> = entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::CommandRefused { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .collect();
    assert!(reasons[0].contains("digest"), "{reasons:?}");
    assert!(reasons[1].contains("does not compile"), "{reasons:?}");
}

#[tokio::test]
async fn a_run_pauses_where_it_rests_resumes_from_its_checkpoint_and_steers_only_its_own_step() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(start(id, "r1", SLOW, digest(SLOW)))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !outcomes(e).is_empty()).await;
    let run = outcomes(&entries)[0].2.clone().unwrap().run;
    assert!(run.is_some(), "{:?}", outcomes(&entries));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !dir.path().join("started").exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the gate never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let on_run = |step: Option<&str>, attempt: Option<u64>| LoopState {
        run: run.clone(),
        step: step.map(str::to_string),
        attempt,
        ..LoopState::default()
    };
    // A step execution that is not the running one: stale.
    commands
        .send(command(
            id,
            "r2",
            on_run(Some("not-running"), Some(1)),
            LoopAction::Steer {
                text: "hurry".into(),
            },
        ))
        .await
        .unwrap();
    commands
        .send(command(id, "r3", on_run(None, None), LoopAction::Pause))
        .await
        .unwrap();
    journal_until(&root, id, |e| outcomes(e).len() == 3).await;
    // The gate is the run's work in progress: it pauses once that rests.
    std::fs::write(dir.path().join("open"), "").unwrap();
    journal_until(&root, id, |e| !ended(e).is_empty()).await;
    commands
        .send(command(id, "r4", on_run(None, None), LoopAction::Resume))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| ended(e).len() == 2).await;
    task.abort();

    let verdicts: Vec<(String, bool)> = outcomes(&entries)
        .into_iter()
        .map(|(r, ok, _)| (r, ok))
        .collect();
    assert_eq!(
        verdicts,
        [
            ("r1".to_string(), true),
            ("r2".to_string(), false),
            ("r3".to_string(), true),
            ("r4".to_string(), true)
        ]
    );
    assert_eq!(
        ended(&entries),
        [RunConclusion::Stopped, RunConclusion::Completed],
        "paused with its checkpoint, then completed from it"
    );
}
