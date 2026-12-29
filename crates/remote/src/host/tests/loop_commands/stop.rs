// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for letting a person stop an agent
// at the step it is working on and decide what happens next, for its clients.
// If your team needs expertise in human oversight of long-running agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-014 UNB-3): a person stops the running step from its row. A
//! `stop_step` ends the turn in flight and the step rests Blocked as "stopped
//! by you", without pausing the loop; one request id has one effect; it is
//! refused when the step is not the one taking a turn, when the loop rests
//! Blocked already, and when it was made against another run.

use super::*;

use sven_vocab::loop_plan::VerdictStatus;
use sven_vocab::Resolution;

const FLOW: &str = r#"api_version: "2"
name: stoppable
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
workflow:
  - name: make
    task: "Make the file."
  - name: after
    task: "Do the next thing."
"#;

/// The first step's turn asks the server to approve a call, so it is in
/// flight, held, until the test decides.
const HELD: &str = r#"
responses:
  - match_type: contains
    pattern: "Make the file"
    tool_calls:
      - id: touch
        tool: shell
        args:
          shell_command: "touch made.txt"
    after_tool_reply: "made"
"#;

/// The first step reports at once that it is blocked.
const BLOCKS: &str = r#"
responses:
  - match_type: contains
    pattern: "Make the file"
    tool_calls:
      - id: c1
        tool: loop
        args: { action: report, status: blocked, obstacle: "the repository is private" }
    after_tool_reply: "blocked"
"#;

fn start_flow(session: Uuid) -> SessionCommand {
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

fn stop(session: Uuid, request: &str, run: &str, step: &str) -> SessionCommand {
    command(
        session,
        request,
        LoopState {
            run: Some(run.into()),
            ..LoopState::default()
        },
        LoopAction::StopStep { step: step.into() },
    )
}

fn run_id(entries: &[sven_journal::Entry]) -> String {
    entries
        .iter()
        .find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })
        .expect("the run started")
}

fn outcome(entries: &[sven_journal::Entry], request: &str) -> Option<(bool, String)> {
    entries.iter().find_map(|e| match &e.body {
        Body::CommandAccepted { request_id, .. } if request_id == request => {
            Some((true, String::new()))
        }
        Body::CommandRefused {
            request_id, reason, ..
        } if request_id == request => Some((false, reason.clone())),
        _ => None,
    })
}

fn stopped_by_you(entries: &[sven_journal::Entry]) -> usize {
    entries
        .iter()
        .filter(|e| {
            matches!(&e.body, Body::LoopVerdict { status: VerdictStatus::Blocked, obstacle, .. }
                if obstacle == "stopped by you")
        })
        .count()
}

#[tokio::test]
async fn a_stop_ends_the_turn_in_flight_and_blocks_the_step_once_for_one_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, mut asked) = scripted_session(dir.path(), HELD).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start_flow(id)).await.unwrap();
    // The turn waits for the server's approval of its call: it is in flight.
    let request = tokio::time::timeout(Duration::from_secs(120), asked.recv())
        .await
        .expect("the step's turn asks")
        .expect("the session is alive");
    assert!(
        matches!(request, ControlEvent::ToolNeedsApproval { .. }),
        "{request:?}"
    );
    let entries = journal_until(&root, id, |e| {
        e.iter().any(|e| matches!(e.body, Body::RunStarted { .. }))
    })
    .await;
    let run = run_id(&entries);
    for _ in 0..2 {
        commands.send(stop(id, "r2", &run, "make")).await.unwrap();
    }
    let entries = journal_until(&root, id, |e| stopped_by_you(e) > 0).await;

    assert_eq!(outcome(&entries, "r2"), Some((true, String::new())));
    assert_eq!(stopped_by_you(&entries), 1, "one effect for one request id");
    assert!(ended(&entries).is_empty(), "Blocked is a rest, not an end");
    assert!(
        !entries.iter().any(|e| matches!(
            &e.body,
            Body::Message { origin: Some(sven_vocab::loop_plan::MessageOrigin::Loop { step, .. }), .. }
                if step == "after"
        )),
        "the loop does not go on to the next step"
    );

    // It is not a pause: Try again (the person's decision) runs the step as
    // a new attempt, and no resume is needed. A stop now finds no turn.
    commands.send(stop(id, "r3", &run, "make")).await.unwrap();
    commands
        .send(command(
            id,
            "r4",
            LoopState {
                run: Some(run.clone()),
                step: entries.iter().rev().find_map(|e| match &e.body {
                    Body::StepStarted { step, .. } => Some(step.clone()),
                    _ => None,
                }),
                ..LoopState::default()
            },
            LoopAction::Resolve {
                task: "make".into(),
                decision: Resolution::Redo,
                by: Some("alice".into()),
            },
        ))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| outcome(e, "r4").is_some()).await;
    task.abort();

    let (accepted, why) = outcome(&entries, "r3").expect("answered");
    assert!(!accepted, "a step that rests has no turn to stop: {why}");
    assert_eq!(outcome(&entries, "r4"), Some((true, String::new())));
}

#[tokio::test]
async fn a_stop_is_refused_when_no_turn_of_that_step_runs_or_it_was_made_against_another_run() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), BLOCKS).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start_flow(id)).await.unwrap();
    let entries = journal_until(&root, id, |e| {
        e.iter().any(|e| {
            matches!(
                &e.body,
                Body::LoopVerdict {
                    status: VerdictStatus::Blocked,
                    ..
                }
            )
        })
    })
    .await;
    let run = run_id(&entries);
    // The loop rests Blocked: nothing runs, so nothing is stopped.
    commands.send(stop(id, "r2", &run, "make")).await.unwrap();
    // Another run than the current one.
    commands
        .send(stop(id, "r3", "another-run", "make"))
        .await
        .unwrap();
    // A step that the plan does not run.
    commands.send(stop(id, "r4", &run, "after")).await.unwrap();
    let entries = journal_until(&root, id, |e| outcome(e, "r4").is_some()).await;
    task.abort();

    for request in ["r2", "r3", "r4"] {
        let (accepted, _) = outcome(&entries, request).expect("answered");
        assert!(!accepted, "{request} is refused");
    }
    assert_eq!(stopped_by_you(&entries), 0, "nothing was stopped");
    assert!(ended(&entries).is_empty());
}
