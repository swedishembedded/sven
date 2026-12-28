// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-002 RUN-6): a task declared `effect: external` that was
//! interrupted after it acted is uncertain. Resumed, the run does not run it
//! again: it waits for a person, with nothing in flight, so a checkpoint
//! taken while it waits resumes waiting. The person decides through the
//! run's steering: `skip` or `done` go on after the task, `redo` runs it
//! again as a new attempt, and the decision is recorded with who made it. A
//! task without the declaration resumes as before.
//!
//! Swedish Embedded AB implements solutions for agent workflows that never
//! repeat a deployment or a message by accident, for its clients. If your
//! team needs expertise in agent runs with outside effects then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_sdk::{
    CancelToken, Engine, Harness, HarnessCheckpoint, HarnessEvent, HarnessRun, Resolution,
    RunOptions, SessionEvent, TraceRecord,
};

const DEPLOY: &str = r#"
api_version: "2"
name: release
execution: { limits: { model_turns: 10 } }
workflow:
  - name: deploy
    effect: external
    task: "Deploy the firmware."
    follow_ups:
      - task: "Report what you deployed."
"#;

/// A model that answers every request but the second, at which it suspends
/// the run and never answers: the run cannot finish that turn before it
/// sees the suspension, however the two race. It counts the requests.
struct SuspendsAtSecondRequest {
    requests: Arc<AtomicUsize>,
    stop: CancelToken,
}

#[async_trait::async_trait]
impl sven_model::ModelProvider for SuspendsAtSecondRequest {
    fn name(&self) -> &str {
        "suspends-at-second"
    }

    fn model_name(&self) -> &str {
        "suspends-at-second"
    }

    async fn complete(
        &self,
        _: sven_model::CompletionRequest,
    ) -> anyhow::Result<sven_model::ResponseStream> {
        if self.requests.fetch_add(1, Ordering::SeqCst) != 1 {
            let done = [ResponseEvent::TextDelta("done".into()), ResponseEvent::Done];
            return Ok(Box::pin(futures::stream::iter(done.map(Ok))));
        }
        self.stop.cancel();
        Ok(Box::pin(futures::stream::pending()))
    }
}

/// A run suspended in `deploy`'s follow-up turn, after its work turn
/// completed: the harness, the checkpoint it leaves and the request count.
async fn interrupted_in_deploy(document: &str) -> (Harness, HarnessCheckpoint, Arc<AtomicUsize>) {
    let token = CancelToken::new();
    let requests = Arc::new(AtomicUsize::new(0));
    let engine = Engine::builder()
        .model_provider(Arc::new(SuspendsAtSecondRequest {
            requests: Arc::clone(&requests),
            stop: token.clone(),
        }) as Arc<_>)
        .build()
        .expect("an engine builds");
    let harness = engine.load_harness_from_str(document).expect("loads");
    let mut run = harness.start(json!({})).expect("starts");
    execute(&mut run, RunOptions::new().suspend_on(token)).await;
    let checkpoint = run
        .checkpoint()
        .expect("a suspended run leaves a checkpoint");
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    (harness, checkpoint, requests)
}

async fn execute(run: &mut HarnessRun, options: RunOptions) -> sven_sdk::HarnessOutcome {
    tokio::time::timeout(Duration::from_secs(60), run.execute(options))
        .await
        .expect("the run stops")
        .expect("an outcome")
}

/// The run's next event; `None` once it publishes no more. A listener that
/// fell behind a busy run skips what it missed (`Lagged`) and goes on, so the
/// event it waits for is never lost to the machine's speed.
async fn next_event(
    events: &mut tokio::sync::broadcast::Receiver<SessionEvent>,
) -> Option<SessionEvent> {
    loop {
        match events.recv().await {
            Ok(event) => return Some(event),
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// Calls `then` once the run says its task is uncertain, again until it
/// reports that the run took it: a steering signal is refused while the run
/// is not yet taking signals, and a refused one asserted in this task would
/// only end this task, leaving the run to wait for ever.
fn on_uncertain(run: &HarnessRun, mut then: impl FnMut() -> bool + Send + 'static) {
    let mut events = run.events();
    tokio::spawn(async move {
        while let Some(event) = next_event(&mut events).await {
            if matches!(
                event,
                SessionEvent::Harness {
                    event: HarnessEvent::Uncertain { .. },
                    ..
                }
            ) {
                while !then() {
                    tokio::task::yield_now().await;
                }
                return;
            }
        }
    });
}

#[tokio::test]
async fn an_interrupted_external_task_waits_for_a_person_and_is_not_repeated() {
    let (harness, checkpoint, requests) = interrupted_in_deploy(DEPLOY).await;
    let mut run = harness
        .resume(checkpoint)
        .expect("an uncertain run resumes");
    let steering = run.steering();
    let asked_meanwhile = Arc::clone(&requests);
    on_uncertain(&run, move || {
        assert_eq!(
            asked_meanwhile.load(Ordering::SeqCst),
            2,
            "nothing asked again"
        );
        steering.resolve("deploy", Resolution::Skip, Some("ana"))
    });
    let outcome = execute(&mut run, RunOptions::new()).await;
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    assert_eq!(requests.load(Ordering::SeqCst), 2, "deploy never ran again");
    assert!(outcome.trace.iter().any(|record| matches!(
        record,
        TraceRecord::UncertainResolved { task, decision: Resolution::Skip, by: Some(by), .. }
            if task == "deploy" && by == "ana"
    )));
}

#[tokio::test]
async fn an_uncertain_run_checkpointed_while_it_waits_resumes_waiting_and_redo_runs_it_again() {
    let (harness, checkpoint, requests) = interrupted_in_deploy(DEPLOY).await;
    let mut run = harness.resume(checkpoint).unwrap();
    let stop = CancelToken::new();
    let stopping = stop.clone();
    on_uncertain(&run, move || {
        stopping.cancel();
        true
    });
    execute(&mut run, RunOptions::new().suspend_on(stop)).await;
    let waiting = run.checkpoint().expect("a checkpoint while it waits");
    assert_eq!(waiting.state(), "WaitingForPerson");
    assert_eq!(requests.load(Ordering::SeqCst), 2);

    let mut run = harness.resume(waiting).expect("it resumes waiting");
    let steering = run.steering();
    let mut events = run.events();
    tokio::spawn(async move {
        // Nothing is asked of the model before the decision; the run's start
        // is its first event, so the decision follows it.
        while let Some(event) = next_event(&mut events).await {
            if matches!(
                event,
                SessionEvent::Harness {
                    event: HarnessEvent::Started { .. },
                    ..
                }
            ) {
                break;
            }
        }
        while !steering.resolve("deploy", Resolution::Redo, None) {
            tokio::task::yield_now().await;
        }
    });
    let outcome = execute(&mut run, RunOptions::new()).await;
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        4,
        "redo runs the task again: its work turn and its follow-up"
    );
}

#[tokio::test]
async fn a_task_without_an_outside_effect_resumes_into_its_interrupted_turn() {
    let plain = DEPLOY.replace("    effect: external\n", "");
    let (harness, checkpoint, requests) = interrupted_in_deploy(&plain).await;
    let mut run = harness.resume(checkpoint).unwrap();
    let outcome = execute(&mut run, RunOptions::new()).await;
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        3,
        "the follow-up is asked again"
    );
}

#[tokio::test]
async fn a_change_of_the_loop_keeps_an_uncertain_task_uncertain_in_the_continuation() {
    let (harness, checkpoint, requests) = interrupted_in_deploy(DEPLOY).await;
    let mut run = harness.resume(checkpoint).unwrap();
    let steering = run.steering();
    on_uncertain(&run, move || steering.supersede());
    let outcome = execute(&mut run, RunOptions::new()).await;
    assert!(
        outcome.superseded(),
        "a run waiting on it stands between tasks"
    );
    let left = run.checkpoint().unwrap();

    let changed = format!("{DEPLOY}  - name: announce\n    task: \"Announce it.\"\n");
    let engine = Engine::builder()
        .model_provider(Arc::new(sven_model_mock::CallbackProvider::new(|_| {
            vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done]
        })) as Arc<_>)
        .build()
        .unwrap();
    let new = engine.load_harness_from_str(&changed).unwrap();
    let continuation = new.continuation(&harness, &left, &[]).unwrap();
    assert!(continuation.carried.is_empty());
    assert!(continuation.uncertain.contains_key("deploy"));

    let mut run = new.start_continuation(continuation).unwrap();
    let steering = run.steering();
    on_uncertain(&run, move || {
        steering.resolve("deploy", Resolution::Done, Some("ana"))
    });
    let outcome = execute(&mut run, RunOptions::new()).await;
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    assert_eq!(requests.load(Ordering::SeqCst), 2, "deploy never ran again");
    assert_eq!(outcome.step_counts().get("announce__work"), Some(&1));
}
