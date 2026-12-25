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
use sven_vocab::{HarnessEvent, PersonVerdict, SessionEvent};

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

/// Its goal's check says it started by writing the FIFO `started`, then
/// blocks reading the FIFO `open` the test releases, and never passes: only a
/// person meets the goal.
const GOAL: &str = r#"api_version: "2"
name: goal
execution: { limits: { model_turns: 12 } }
gates:
  made:
    command: [sh, -c, 'echo go > started; cat open; false']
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
            digest: Some(digest(text)),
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

/// Waits for the conversation's journal to satisfy `done`: reads it, and
/// when it does not yet, waits for the host's next upload notice (the host
/// sends one for every journal append) instead of polling. The timeout only
/// guards against a hang; no outcome depends on it.
async fn journal_until(
    root: &std::path::Path,
    conversation: Uuid,
    sent: &mut mpsc::Receiver<Upload>,
    done: impl Fn(&[sven_journal::Entry]) -> bool,
) -> Vec<sven_journal::Entry> {
    let wait = async {
        loop {
            let entries = sven_journal::read(root, &conversation.to_string()).unwrap_or_default();
            if done(&entries) {
                return entries;
            }
            assert!(sent.recv().await.is_some(), "the host stopped");
        }
    };
    tokio::time::timeout(Duration::from_secs(600), wait)
        .await
        .expect("the journal never got there")
}

/// Waits for the host to forward the harness event `wanted` accepts. The
/// harness journals its events itself, so the journal is not read for them.
async fn event_until(sent: &mut mpsc::Receiver<Upload>, wanted: impl Fn(&HarnessEvent) -> bool) {
    let wait = async {
        while let Some(upload) = sent.recv().await {
            if let Upload::Event(event) = upload {
                if let ControlEvent::Session {
                    event: SessionEvent::Harness { event, .. },
                    ..
                } = *event
                {
                    if wanted(&event) {
                        return;
                    }
                }
            }
        }
        panic!("the host stopped");
    };
    tokio::time::timeout(Duration::from_secs(600), wait)
        .await
        .expect("the event never came");
}

/// A FIFO at `path`, so a reader or writer blocks until the test is at the
/// other end.
fn fifo(path: std::path::PathBuf) -> std::path::PathBuf {
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    path
}

#[tokio::test]
async fn a_person_answers_only_the_gate_the_run_waits_at() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, mut sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, REVIEWED)).await.unwrap();
    event_until(&mut sent, |e| matches!(e, HarnessEvent::PersonAsked { .. })).await;
    let entries = journal_until(&root, id, &mut sent, |e| !outcomes(e).is_empty()).await;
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
                comments: Vec::new(),
                subject: None,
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
    let entries = journal_until(&root, id, &mut sent, |e| {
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
    let (actor, mut sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    fifo(dir.path().join("started"));
    let open = fifo(dir.path().join("open"));
    commands.send(start(id, GOAL)).await.unwrap();
    let entries = journal_until(&root, id, &mut sent, |e| !outcomes(e).is_empty()).await;
    let run = outcomes(&entries)[0].2.clone();
    // The check is running once it writes the FIFO.
    let started = dir.path().join("started");
    tokio::task::spawn_blocking(move || std::fs::read(started).unwrap())
        .await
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
    // Another step execution than the running one: stale. Its outcome is
    // journaled after the running step's start, which names the step.
    commands.send(met("r2", "after")).await.unwrap();
    let entries = journal_until(&root, id, &mut sent, |e| outcomes(e).len() == 2).await;
    let work = entries
        .iter()
        .find_map(|e| match &e.body {
            Body::StepStarted { step, .. } if step.starts_with("work") => Some(step.clone()),
            _ => None,
        })
        .expect("the running step started before the goal check ran");
    commands.send(met("r3", &work)).await.unwrap();
    journal_until(&root, id, &mut sent, |e| outcomes(e).len() == 3).await;
    // The check that was running ends (and fails); the person's word stands.
    tokio::task::spawn_blocking(move || std::fs::write(open, "").unwrap())
        .await
        .unwrap();
    let entries = journal_until(&root, id, &mut sent, |e| !ended(e).is_empty()).await;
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

const REVIEWED_ITEM: &str = r#"api_version: "2"
name: reviewed
execution: { limits: { model_turns: 4 } }
gates:
  review:
    person:
      instructions: "Does the prototype fit?"
      subject: { item: "prototype-v2" }
workflow:
  - name: plan
    model_only: true
    task: "Write a plan."
    verify: [review]
"#;

#[tokio::test]
async fn an_answer_for_an_earlier_version_of_the_subject_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, mut sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, REVIEWED_ITEM)).await.unwrap();
    event_until(&mut sent, |e| {
        matches!(e, HarnessEvent::PersonAsked { subject: Some(s), .. } if s.of == "prototype-v2")
    })
    .await;
    let entries = journal_until(&root, id, &mut sent, |e| !outcomes(e).is_empty()).await;
    let on_run = LoopState {
        run: outcomes(&entries)[0].2.clone(),
        ..LoopState::default()
    };
    let answer = |request: &str, judged: &str| {
        command(
            id,
            request,
            on_run.clone(),
            LoopAction::AnswerGate {
                gate: "review".into(),
                verdict: PersonVerdict::Accept,
                findings: String::new(),
                by: Some("ana".into()),
                comments: Vec::new(),
                subject: Some(judged.into()),
            },
        )
    };
    commands.send(answer("r2", "prototype-v1")).await.unwrap();
    commands.send(answer("r3", "prototype-v2")).await.unwrap();
    let entries = journal_until(&root, id, &mut sent, |e| {
        !ended(e).is_empty() && outcomes(e).len() == 3
    })
    .await;
    task.abort();

    let seen = outcomes(&entries);
    let verdicts: Vec<(&str, bool)> = seen.iter().map(|(r, ok, _)| (r.as_str(), *ok)).collect();
    assert_eq!(verdicts, [("r1", true), ("r2", false), ("r3", true)]);
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
}
