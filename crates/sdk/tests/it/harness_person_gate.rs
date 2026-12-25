// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a gate can take its verdict from a person. The run waits for the
//! person (a state of its own, with nothing in flight), the host shows the
//! instructions and evidence it is told of, and the answer (accept, reject
//! with findings, or block) arrives through the run's steering channel. The
//! answer is typed gate output later tasks and repair turns read; a rejection
//! earns the task's repair turns as a failed check does, a block ends the
//! run, and a run checkpointed while it waits resumes waiting.
//!
//! Swedish Embedded AB implements solutions for putting a person's judgement
//! inside an automated agent workflow for its clients. If your team needs
//! expertise in supervised agent work then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use sven_model::{MessageContent, ResponseEvent, Role};
use sven_model_mock::CallbackProvider;
use sven_sdk::{
    CancelToken, Engine, HarnessEvent, HarnessRun, HarnessSteering, PersonAnswer, PersonVerdict,
    RunOptions, SessionEvent,
};

const REVIEWED: &str = r#"
api_version: "2"
name: reviewed
execution: { limits: { model_turns: 6 } }
gates:
  review:
    person:
      instructions: "Is this plan sound? {{ tasks.plan.output }}"
      evidence: [plan.md]
      role: plan-reviewer
workflow:
  - name: plan
    task: Write a plan.
    verify: [review]
    repair: { attempts: 1 }
  - name: build
    task: "Build it. The reviewer said: {{ gates.review.findings }}"
outputs:
  verdict: { type: string, value: "{{ gates.review.verdict }}" }
  by: { type: string, value: "{{ gates.review.by }}" }
"#;

/// An engine whose model answers `plan v<n>` and records every last user
/// message it was sent.
fn engine(asked: &Arc<Mutex<Vec<String>>>) -> Engine {
    let asked = Arc::clone(asked);
    Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(move |request| {
            let last = request
                .messages
                .iter()
                .rev()
                .find(|m| m.role == Role::User)
                .and_then(|m| match &m.content {
                    MessageContent::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            let mut asked = asked.lock().unwrap();
            asked.push(last);
            let answer = format!("plan v{}", asked.len());
            vec![ResponseEvent::TextDelta(answer), ResponseEvent::Done]
        })) as Arc<_>)
        .build()
        .expect("an engine builds")
}

fn answer(verdict: PersonVerdict, findings: &str) -> PersonAnswer {
    PersonAnswer {
        verdict,
        findings: findings.to_string(),
        by: Some("ana".to_string()),
        comments: Vec::new(),
        subject: None,
    }
}

/// Answers each question the run asks with the next of `answers`, as a host
/// that shows the person the gate would; collects what it was asked.
fn answering(
    run: &HarnessRun,
    answers: Vec<PersonAnswer>,
) -> (Arc<Mutex<Vec<Value>>>, tokio::task::JoinHandle<()>) {
    let steering: HarnessSteering = run.steering();
    let mut events = run.events();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let shown = Arc::clone(&seen);
    let task = tokio::spawn(async move {
        let mut answers = answers.into_iter();
        while let Ok(event) = events.recv().await {
            let SessionEvent::Harness {
                event: event @ HarnessEvent::PersonAsked { .. },
                ..
            } = event
            else {
                continue;
            };
            shown
                .lock()
                .unwrap()
                .push(serde_json::to_value(&event).unwrap());
            let HarnessEvent::PersonAsked { gate, .. } = &event else {
                unreachable!()
            };
            match answers.next() {
                Some(answer) => assert!(steering.answer(gate, &answer), "the answer is taken"),
                None => return,
            }
        }
    });
    (seen, task)
}

async fn finish(run: &mut HarnessRun, options: RunOptions) -> sven_sdk::HarnessOutcome {
    tokio::time::timeout(Duration::from_secs(60), run.execute(options))
        .await
        .expect("the run ends")
        .expect("an outcome")
}

#[tokio::test]
async fn a_rejection_earns_a_repair_and_an_acceptance_lets_the_run_go_on() {
    let workspace = tempfile::tempdir().unwrap();
    let asked = Arc::default();
    let mut run = engine(&asked)
        .load_harness_from_str(REVIEWED)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap();
    let (shown, host) = answering(
        &run,
        vec![
            answer(PersonVerdict::Reject, "add a test plan"),
            answer(PersonVerdict::Accept, "good now"),
        ],
    );
    let outcome = finish(&mut run, RunOptions::new()).await;
    host.abort();
    let Some(Ok(value)) = &outcome.result else {
        panic!("{:?}", outcome.result)
    };
    assert_eq!(value["verdict"], "accept");
    assert_eq!(value["by"], "ana");

    let shown = shown.lock().unwrap().clone();
    assert_eq!(shown.len(), 2, "asked once per attempt: {shown:?}");
    assert_eq!(shown[0]["instructions"], "Is this plan sound? plan v1");
    assert_eq!(shown[0]["evidence"], json!(["plan.md"]));
    assert_eq!(shown[0]["role"], "plan-reviewer", "the host can route it");
    assert_eq!(shown[1]["role"], "plan-reviewer");
    assert_eq!(shown[1]["instructions"], "Is this plan sound? plan v2");

    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 3, "plan, its repair, build: {asked:?}");
    assert!(
        asked[1].contains("add a test plan"),
        "the repair reads the findings"
    );
    assert!(
        asked[2].contains("good now"),
        "a later task reads the answer"
    );
}

#[tokio::test]
async fn a_block_ends_the_run_with_the_persons_findings() {
    let asked = Arc::default();
    let mut run = engine(&asked)
        .load_harness_from_str(REVIEWED)
        .unwrap()
        .start(json!({}))
        .unwrap();
    let (_, host) = answering(&run, vec![answer(PersonVerdict::Block, "wrong customer")]);
    let outcome = finish(&mut run, RunOptions::new()).await;
    host.abort();
    let Some(Err(failure)) = &outcome.result else {
        panic!("{:?}", outcome.result)
    };
    assert_eq!(failure.code, "blocked_by_person");
    assert!(failure.message.contains("wrong customer"), "{failure:?}");
}

#[tokio::test]
async fn a_run_checkpointed_while_it_waits_resumes_waiting() {
    let asked = Arc::default();
    let harness = engine(&asked).load_harness_from_str(REVIEWED).unwrap();
    let mut run = harness.start(json!({})).unwrap();
    // The host suspends the run as soon as it waits for the person.
    let suspend = CancelToken::new();
    let mut events = run.events();
    let stop = suspend.clone();
    let watcher = tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let SessionEvent::Harness {
                event: HarnessEvent::PersonAsked { .. },
                ..
            } = event
            {
                stop.cancel();
                return;
            }
        }
    });
    let outcome = finish(&mut run, RunOptions::new().suspend_on(suspend)).await;
    watcher.await.unwrap();
    assert!(outcome.result.is_none(), "suspended, no verdict");
    let checkpoint = run.checkpoint().expect("a checkpoint");
    assert_eq!(checkpoint.state(), "WaitingForPerson");

    // The resumed run asks nothing again and waits; the answer the host
    // passes on once it runs lets it go on.
    let mut resumed = harness.resume(checkpoint).unwrap();
    let steering = resumed.steering();
    let mut events = resumed.events();
    let host = tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            if let SessionEvent::Harness {
                event: HarnessEvent::Started { .. },
                ..
            } = event
            {
                assert!(steering.answer("review", &answer(PersonVerdict::Accept, "ok")));
                return;
            }
        }
    });
    let outcome = finish(&mut resumed, RunOptions::new()).await;
    host.await.unwrap();
    assert!(
        matches!(&outcome.result, Some(Ok(v)) if v["verdict"] == "accept"),
        "{:?}",
        outcome.result
    );
    assert_eq!(asked.lock().unwrap().len(), 2, "plan once, then build");
}

/// A gate that names what it reviews: the plan's text of each attempt.
const SUBJECT: &str = r#"
api_version: "2"
name: reviewed
execution: { limits: { model_turns: 6 } }
gates:
  review:
    person:
      instructions: "Review the plan."
      subject: { changes: "{{ tasks.plan.output }}" }
workflow:
  - name: plan
    task: Write a plan.
    verify: [review]
    repair: { attempts: 1 }
"#;

#[tokio::test]
async fn a_review_names_its_subject_and_its_comments_reach_the_repair() {
    let asked = Arc::default();
    let mut run = engine(&asked)
        .load_harness_from_str(SUBJECT)
        .unwrap()
        .start(json!({}))
        .unwrap();
    let steering: HarnessSteering = run.steering();
    let mut events = run.events();
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let shown = Arc::clone(&seen);
    let host = tokio::spawn(async move {
        let mut asks = 0;
        while let Ok(event) = events.recv().await {
            let SessionEvent::Harness {
                event: event @ HarnessEvent::PersonAsked { .. },
                ..
            } = event
            else {
                continue;
            };
            shown
                .lock()
                .unwrap()
                .push(serde_json::to_value(&event).unwrap());
            asks += 1;
            if asks == 1 {
                let mut reject = answer(PersonVerdict::Reject, "");
                reject.subject = Some("plan v1".into());
                reject.comments = vec![sven_sdk::ReviewComment {
                    path: Some("plan.md".into()),
                    lines: Some([3, 4]),
                    text: "add a test plan".into(),
                }];
                assert!(steering.answer("review", &reject));
            } else {
                // An answer for the earlier version changes nothing (REV-4);
                // the answer for the version asked settles the gate.
                let mut stale = answer(PersonVerdict::Block, "stale");
                stale.subject = Some("plan v1".into());
                assert!(steering.answer("review", &stale));
                let mut accept = answer(PersonVerdict::Accept, "good");
                accept.subject = Some("plan v2".into());
                assert!(steering.answer("review", &accept));
                return;
            }
        }
    });
    let outcome = finish(&mut run, RunOptions::new()).await;
    host.await.unwrap();
    assert!(
        outcome.result.as_ref().is_some_and(Result::is_ok),
        "{:?}",
        outcome.result
    );
    let shown = seen.lock().unwrap().clone();
    assert_eq!(
        shown[0]["subject"],
        json!({"kind": "changes", "of": "plan v1"})
    );
    assert_eq!(
        shown[1]["subject"],
        json!({"kind": "changes", "of": "plan v2"})
    );
    let asked = asked.lock().unwrap().clone();
    assert!(
        asked[1].contains("plan.md:3-4: add a test plan"),
        "the repair reads each comment with its place: {asked:?}"
    );
}
