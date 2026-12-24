// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for putting a person's judgement
// inside automated agent workflows, for its clients. If your team needs
// expertise in supervised agent runs then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-002 PRO-1, LANG-2, GOAL-2): a person answers a run's gate
//! and controls the goal of the step that runs through loop commands. An
//! answer is taken only for the gate the run waits at; a goal control only
//! for the running step execution and attempt. Each outcome is journaled,
//! and the person's decision is recorded with who made it.

use super::*;

use serde_json::json;
use sven_control::loops::{GoalChange, LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, RunConclusion};
use sven_vocab::{HarnessEvent, PersonVerdict};

const REVIEWED: &str = r#"api_version: "2"
name: reviewed
execution: { limits: { model_turns: 4 } }
gates:
  review:
    person:
      instructions: "Is this plan sound?"
workflow:
  - name: plan
    model_only: true
    task: "Write a plan."
    verify: [review]
outputs:
  verdict: { type: string, value: "{{ gates.review.verdict }}" }
"#;

/// Its goal's check runs until the test creates `open`, says it started by
/// creating `started`, and never passes: only a person meets the goal.
const GOAL: &str = r#"api_version: "2"
name: goal
execution: { limits: { model_turns: 12 } }
gates:
  made:
    command: [sh, -c, 'touch started; until [ -e open ]; do sleep 0.05; done; false']
    timeout: 600
workflow:
  - name: work
    task: "Work."
    goal: { objective: "the work is done", check: made, max_turns: 6 }
  - name: after
    model_only: true
    task: "Report."
"#;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Write a plan"
    reply: "plan v1"
  - match_type: contains
    pattern: "Report"
    reply: "reported"
  - match_type: contains
    pattern: "Work"
    reply: "working"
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

fn start(session: Uuid, text: &str) -> SessionCommand {
    command(
        session,
        "r1",
        LoopState::default(),
        LoopAction::Start {
            revision: text.into(),
            digest: digest(text),
            inputs: json!({}),
            thread: "main".into(),
        },
    )
}

/// Each loop command outcome, as (request, accepted, run named).
fn outcomes(entries: &[sven_journal::Entry]) -> Vec<(String, bool, Option<String>)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::CommandAccepted {
                request_id, state, ..
            } if request_id.starts_with('r') => {
                Some((request_id.clone(), true, state.clone().and_then(|s| s.run)))
            }
            Body::CommandRefused {
                request_id, state, ..
            } if request_id.starts_with('r') => {
                Some((request_id.clone(), false, state.clone().and_then(|s| s.run)))
            }
            _ => None,
        })
        .collect()
}

fn ended(entries: &[sven_journal::Entry]) -> Vec<RunConclusion> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::RunEnded { conclusion, .. } => Some(*conclusion),
            _ => None,
        })
        .collect()
}

/// Waits for the conversation's journal to satisfy `done`.
async fn journal_until(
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
            "the journal never got there: {:?}",
            entries.iter().map(|e| e.body.kind()).collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn asked(entries: &[sven_journal::Entry]) -> bool {
    entries.iter().any(|e| {
        matches!(
            &e.body,
            Body::RunProgress {
                event: HarnessEvent::PersonAsked { .. },
                ..
            }
        )
    })
}

#[tokio::test]
async fn a_person_answers_only_the_gate_the_run_waits_at() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, REVIEWED)).await.unwrap();
    let entries = journal_until(&root, id, asked).await;
    let run = outcomes(&entries)[0].2.clone();
    let on_run = LoopState {
        run: run.clone(),
        ..LoopState::default()
    };
    let answer = |request: &str, gate: &str, verdict| {
        command(
            id,
            request,
            on_run.clone(),
            LoopAction::AnswerGate {
                gate: gate.into(),
                verdict,
                findings: "sound".into(),
                by: Some("ana".into()),
            },
        )
    };
    commands
        .send(answer("r2", "elsewhere", PersonVerdict::Accept))
        .await
        .unwrap();
    commands
        .send(answer("r3", "review", PersonVerdict::Accept))
        .await
        .unwrap();
    // The same request again has no second effect; r4 closes the batch.
    commands
        .send(answer("r3", "review", PersonVerdict::Accept))
        .await
        .unwrap();
    commands
        .send(answer("r4", "elsewhere", PersonVerdict::Accept))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| {
        !ended(e).is_empty() && outcomes(e).len() == 4
    })
    .await;
    task.abort();

    let seen = outcomes(&entries);
    let verdicts: Vec<(&str, bool)> = seen.iter().map(|(r, ok, _)| (r.as_str(), *ok)).collect();
    assert_eq!(
        verdicts,
        [("r1", true), ("r2", false), ("r3", true), ("r4", false)]
    );
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert!(
        entries.iter().any(|e| matches!(&e.body,
            Body::RunProgress { event: HarnessEvent::PersonAnswered { gate, verdict, by, .. }, .. }
            if gate == "review" && *verdict == PersonVerdict::Accept && by.as_deref() == Some("ana"))),
        "the person's answer and who gave it are recorded"
    );
}

#[tokio::test]
async fn a_person_marks_the_running_steps_goal_met_and_the_loop_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, GOAL)).await.unwrap();
    let entries = journal_until(&root, id, |e| !outcomes(e).is_empty()).await;
    let run = outcomes(&entries)[0].2.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while !dir.path().join("started").exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the check never started"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The running step execution, as the journal names it.
    let entries = journal_until(&root, id, |e| {
        e.iter()
            .any(|e| matches!(&e.body, Body::StepStarted { step, .. } if step.starts_with("work")))
    })
    .await;
    let work = entries
        .iter()
        .find_map(|e| match &e.body {
            Body::StepStarted { step, .. } if step.starts_with("work") => Some(step.clone()),
            _ => None,
        })
        .unwrap();
    let met = |request: &str, step: &str| {
        command(
            id,
            request,
            LoopState {
                run: run.clone(),
                step: Some(step.into()),
                attempt: Some(1),
                ..LoopState::default()
            },
            LoopAction::Goal {
                control: GoalChange::Met,
                objective: None,
                by: Some("ana".into()),
            },
        )
    };
    // Another step execution than the running one: stale.
    commands.send(met("r2", "after")).await.unwrap();
    commands.send(met("r3", &work)).await.unwrap();
    journal_until(&root, id, |e| outcomes(e).len() == 3).await;
    // The check that was running ends (and fails); the person's word stands.
    std::fs::write(dir.path().join("open"), "").unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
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
            ("r3".to_string(), true)
        ],
        "{:?}",
        entries
            .iter()
            .filter_map(|e| match &e.body {
                Body::CommandRefused { reason, .. } => Some(reason),
                _ => None,
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert!(
        entries.iter().any(|e| matches!(&e.body,
            Body::GoalMet { by, step, .. }
            if by.as_deref() == Some("ana") && step.as_deref() == Some(work.as_str()))),
        "the person's decision is recorded: {:?}",
        entries.iter().map(|e| e.body.kind()).collect::<Vec<_>>()
    );
}
