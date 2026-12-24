// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a task can have a goal. The goal policy that drives an interactive
//! goal drives the task's agent: after each turn its check (a command gate)
//! runs, and the agent is prompted again until the goal is met or it gives
//! up; giving up ends the task's attempt as failed with the agent's reason.
//! A person changes, clears or marks met the goal of the step that runs
//! through the run's steering channel; marking it met lets the run go on to
//! the next step and is recorded as the person's decision, in the trace and
//! in the journal.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use sven_model::{CompletionRequest, MessageContent, ResponseEvent, Role};
use sven_model_mock::CallbackProvider;
use sven_sdk::{Engine, GoalControl, HarnessRun, HarnessSteering, RunOptions, TraceRecord};

const CHECKED: &str = r#"
api_version: "2"
name: goaled
execution: { limits: { model_turns: 12 } }
gates:
  made: { command: [test, -f, done.txt], timeout: 10 }
workflow:
  - name: work
    task: Make done.txt.
    goal: { objective: "done.txt exists", check: made, max_turns: 4 }
  - name: after
    task: Report.
outputs:
  work: { type: string, value: "{{ tasks.work.output }}" }
"#;

const UNCHECKED: &str = r#"
api_version: "2"
name: reported
execution: { limits: { model_turns: 12 } }
workflow:
  - name: work
    task: Ship the fix.
    goal: the fix is shipped
  - name: after
    task: Report.
"#;

/// The text of the last user message of `request`.
fn last_user(request: &CompletionRequest) -> String {
    request
        .messages
        .iter()
        .rev()
        .find(|m| m.role == Role::User)
        .and_then(|m| match &m.content {
            MessageContent::Text(t) => Some(t.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

fn text(answer: &str) -> Vec<ResponseEvent> {
    vec![ResponseEvent::TextDelta(answer.into()), ResponseEvent::Done]
}

fn report(arguments: Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: "g1".into(),
            name: "update_goal".into(),
            arguments: arguments.to_string(),
        },
        ResponseEvent::Done,
    ]
}

type Reply = dyn Fn(usize, &CompletionRequest) -> Vec<ResponseEvent> + Send + Sync;

/// An engine whose model answers request `n` (from 0) with `reply`, and
/// keeps every last user message.
fn engine(asked: &Arc<Mutex<Vec<String>>>, reply: Arc<Reply>) -> Engine {
    let asked = Arc::clone(asked);
    Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(move |request| {
            let n = {
                let mut asked = asked.lock().unwrap();
                asked.push(last_user(request));
                asked.len() - 1
            };
            reply(n, request)
        })) as Arc<_>)
        .build()
        .expect("an engine builds")
}

async fn finish(run: &mut HarnessRun) -> sven_sdk::HarnessOutcome {
    tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome")
}

#[tokio::test]
async fn the_agent_is_prompted_again_until_the_check_passes() {
    let workspace = tempfile::tempdir().unwrap();
    let file = workspace.path().join("done.txt");
    let asked = Arc::default();
    let reply: Arc<Reply> = Arc::new(move |n, _| match n {
        0 => text("thinking about it"),
        1 => {
            std::fs::write(&file, "ok").unwrap();
            text("made it")
        }
        _ => text("reported"),
    });
    let mut run = engine(&asked, reply)
        .load_harness_from_str(CHECKED)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap();
    let outcome = finish(&mut run).await;
    assert!(
        matches!(&outcome.result, Some(Ok(v)) if v["work"] == "made it"),
        "{:?}",
        outcome.result
    );
    let asked = asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        3,
        "two goal turns, then the next task: {asked:?}"
    );
    assert!(asked[0].contains("Make done.txt.") && asked[0].contains("done.txt exists"));
    assert!(
        asked[1].contains("[Goal turn 2 of 4]") && asked[1].contains("does not pass yet"),
        "the second turn says what the check showed: {}",
        asked[1]
    );
    let met = outcome.trace.iter().any(|r| {
        matches!(r, TraceRecord::Goal { change, goal, by, .. }
            if change == "met" && goal.verified && by.is_none())
    });
    assert!(met, "the check met the goal: {:?}", outcome.trace);
}

#[tokio::test]
async fn a_goal_the_agent_gives_up_on_fails_the_attempt_with_its_reason() {
    let asked = Arc::default();
    let reply: Arc<Reply> = Arc::new(|n, request| {
        assert!(
            request.tools.iter().any(|t| t.name == "update_goal"),
            "the agent is offered the report tool: {:?}",
            request
                .tools
                .iter()
                .map(|t| t.name.clone())
                .collect::<Vec<_>>()
        );
        if n % 2 == 0 {
            report(json!({
                "status": "blocked",
                "blocker": "the deploy key is missing",
                "evidence": "permission denied",
            }))
        } else {
            text("blocked")
        }
    });
    let mut run = engine(&asked, reply)
        .load_harness_from_str(UNCHECKED)
        .unwrap()
        .start(json!({}))
        .unwrap();
    let outcome = finish(&mut run).await;
    let Some(Err(failure)) = &outcome.result else {
        panic!("{:?}", outcome.result)
    };
    assert_eq!(failure.code, "goal_given_up");
    assert!(
        failure.message.contains("the deploy key is missing"),
        "{failure:?}"
    );
    assert!(
        !asked.lock().unwrap().iter().any(|m| m.contains("Report.")),
        "the next task did not run"
    );
}

#[tokio::test]
async fn a_person_changes_the_goal_and_marks_it_met_and_the_run_goes_on() {
    let journals = tempfile::tempdir().unwrap();
    let steering: Arc<Mutex<Option<HarnessSteering>>> = Arc::default();
    let slot = Arc::clone(&steering);
    let asked = Arc::default();
    let reply: Arc<Reply> = Arc::new(move |n, _| {
        let steering = slot.lock().unwrap().clone().expect("a steering handle");
        match n {
            0 => {
                let change = GoalControl::Change {
                    objective: "the fix is shipped and announced".into(),
                };
                assert!(steering.goal("work", &change, Some("ana")));
                text("working")
            }
            1 => {
                assert!(steering.goal("work", &GoalControl::Met, Some("ana")));
                text("still working")
            }
            _ => text("reported"),
        }
    });
    let journal =
        sven_journal::Journal::open(journals.path(), "c1", sven_journal::Writer::host("host-1"))
            .unwrap();
    let mut run = engine(&asked, reply)
        .load_harness_from_str(UNCHECKED)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .with_journal(journal);
    *steering.lock().unwrap() = Some(run.steering());
    let outcome = finish(&mut run).await;
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    let asked = asked.lock().unwrap().clone();
    assert_eq!(
        asked.len(),
        3,
        "two goal turns, then the next task: {asked:?}"
    );
    assert!(
        asked[1].contains("the fix is shipped and announced"),
        "the next turn works toward the changed goal: {}",
        asked[1]
    );
    assert_eq!(asked[2], "Report.");

    let decided: Vec<(&str, Option<&str>)> = outcome
        .trace
        .iter()
        .filter_map(|r| match r {
            TraceRecord::Goal { change, by, .. } => Some((change.as_str(), by.as_deref())),
            _ => None,
        })
        .filter(|(_, by)| by.is_some())
        .collect();
    assert_eq!(decided, [("changed", Some("ana")), ("met", Some("ana"))]);

    let entries = sven_journal::read(journals.path(), "c1").unwrap();
    let met = entries.iter().find_map(|e| match &e.body {
        sven_journal::Body::GoalMet { goal, by, .. } => Some((goal.clone(), by.clone(), &e.writer)),
        _ => None,
    });
    let (goal, by, writer) = met.expect("a goal_met entry");
    assert_eq!(by.as_deref(), Some("ana"), "the person's decision");
    assert!(
        !goal.verified,
        "a person's decision is not a verified check"
    );
    assert_eq!(writer.id, "host-1");
}
