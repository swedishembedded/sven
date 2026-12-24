// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-002 RUN-1, RUN-3, D-20): a run told that its loop changed
//! finishes the task it is in, stops before the next one and ends
//! superseded, leaving its state. A run of the new revision starts from a
//! continuation of it, which sven checks first: tasks that completed with an
//! unchanged definition and unchanged reads are carried, not run again;
//! changed tasks, and tasks that read what changed, run. A continuation
//! starts only the plan it was built for, and is built only from a
//! checkpoint of the plan it names. A start without one is a clean run.
//!
//! Swedish Embedded AB implements solutions for continuing long agent work
//! after its definition changed for its clients. If your team needs expertise
//! in resumable, verifiable agent workflows then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sven_model::{MessageContent, ResponseEvent, Role};
use sven_sdk::journal::{Body, Journal, RunConclusion, Writer};
use sven_sdk::{
    CallError, Engine, Harness, HarnessCheckpoint, HarnessRun, HarnessSteering, RunOptions,
    TraceRecord,
};

const V1: &str = r#"
api_version: "2"
name: feature
execution: { limits: { model_turns: 12 } }
workflow:
  - name: plan
    task: "Plan the feature."
  - name: build
    task: "Build from {{ tasks.plan.output }}."
  - name: report
    task: "Report v1."
outputs:
  built: { type: string, value: "{{ tasks.build.output }}" }
  report: { type: string, value: "{{ tasks.report.output }}" }
"#;

/// A model that answers each request as its function says, or never.
struct Answers(
    Arc<dyn Fn(sven_model::CompletionRequest) -> Option<Vec<ResponseEvent>> + Send + Sync>,
);

#[async_trait::async_trait]
impl sven_model::ModelProvider for Answers {
    fn name(&self) -> &str {
        "answers"
    }

    fn model_name(&self) -> &str {
        "answers"
    }

    async fn complete(
        &self,
        request: sven_model::CompletionRequest,
    ) -> anyhow::Result<sven_model::ResponseStream> {
        match (self.0)(request) {
            Some(events) => Ok(Box::pin(futures::stream::iter(events.into_iter().map(Ok)))),
            None => Ok(Box::pin(futures::stream::pending())),
        }
    }
}

/// Every prompt the model was sent, and the run to tell when `build` is
/// asked.
#[derive(Clone, Default)]
struct Script {
    asked: Arc<Mutex<Vec<String>>>,
    supersede_at_build: Arc<Mutex<Option<HarnessSteering>>>,
    suspend_at_report: Arc<Mutex<Option<sven_sdk::CancelToken>>>,
    journal: Arc<Mutex<Option<Journal>>>,
}

impl Script {
    fn engine(&self) -> Engine {
        let script = self.clone();
        Engine::builder()
            .model_provider(Arc::new(Answers(Arc::new(move |request| {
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
                if last.starts_with("Build") {
                    if let Some(steering) = script.supersede_at_build.lock().unwrap().take() {
                        assert!(steering.supersede(), "the run takes the change");
                    }
                }
                script.asked.lock().unwrap().push(last.clone());
                if last.starts_with("Report") {
                    if let Some(stop) = script.suspend_at_report.lock().unwrap().take() {
                        // Suspends the run and never answers: it cannot finish
                        // the turn before it sees the suspension.
                        stop.cancel();
                        return None;
                    }
                }
                let answer = format!("answer to: {last}");
                Some(vec![ResponseEvent::TextDelta(answer), ResponseEvent::Done])
            }))) as Arc<_>)
            .build()
            .expect("an engine builds")
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

async fn execute(run: &mut HarnessRun) -> sven_sdk::HarnessOutcome {
    tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run stops")
        .expect("an outcome")
}

/// A run of V1 told during `build` that its loop changed: the harness and
/// what it left.
async fn superseded_during_build(script: &Script) -> (Harness, String, HarnessCheckpoint) {
    let harness = script.engine().load_harness_from_str(V1).unwrap();
    let mut run = harness.start(json!({})).unwrap();
    if let Some(journal) = script.journal.lock().unwrap().clone() {
        run = run.with_journal(journal);
    }
    *script.supersede_at_build.lock().unwrap() = Some(run.steering());
    let outcome = execute(&mut run).await;
    assert!(outcome.superseded(), "{:?}", outcome.trace.last());
    assert!(outcome.result.is_none());
    assert_eq!(
        script.asked(),
        [
            "Plan the feature.",
            "Build from answer to: Plan the feature.."
        ],
        "the task it was in finishes; the next one does not start"
    );
    let left = run.checkpoint().expect("a superseded run leaves its state");
    (harness, run.run_id().to_string(), left)
}

fn carried(trace: &[TraceRecord]) -> Vec<String> {
    trace
        .iter()
        .filter_map(|r| match r {
            TraceRecord::TaskCarried { task, .. } => Some(task.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_continuation_carries_the_unchanged_tasks_and_runs_the_changed_ones() {
    let script = Script::default();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();
    *script.journal.lock().unwrap() = Some(journal.clone());
    let (old, old_run, left) = superseded_during_build(&script).await;
    let new = script
        .engine()
        .load_harness_from_str(&V1.replace("Report v1.", "Report v2."))
        .unwrap();
    let continuation = new.continuation(&old, &left, &[]).expect("builds");
    let names: Vec<&str> = continuation
        .carried
        .iter()
        .map(|c| c.task.as_str())
        .collect();
    assert_eq!(names, ["build", "plan"]);
    assert_eq!(continuation.earlier_runs, std::slice::from_ref(&old_run));

    let mut run = new
        .start_continuation(continuation)
        .expect("checked and started")
        .with_journal(journal.clone());
    assert_ne!(run.run_id(), old_run, "a new run");
    let new_run = run.run_id().to_string();
    let outcome = execute(&mut run).await;
    assert_eq!(script.asked(), ["Report v2."], "only the changed task runs");
    let Some(Ok(value)) = &outcome.result else {
        panic!("{:?}", outcome.result);
    };
    assert_eq!(
        value["built"],
        "answer to: Build from answer to: Plan the feature.."
    );
    assert_eq!(carried(&outcome.trace), ["plan", "build"]);
    assert!(matches!(
        outcome.trace.first(),
        Some(TraceRecord::Continued { from_run, .. }) if *from_run == old_run
    ));

    // The journal records the supersede, the new run's start and what it
    // carried, by digest, in that order.
    let entries = journal.entries().unwrap();
    let at = |wanted: &dyn Fn(&Body) -> bool| entries.iter().position(|e| wanted(&e.body));
    let ended = at(
        &|b| matches!(b, Body::RunEnded { run, conclusion: RunConclusion::Superseded, .. } if *run == old_run),
    );
    let started = at(&|b| matches!(b, Body::RunStarted { run, .. } if *run == new_run));
    let continued = at(&|b| {
        matches!(b, Body::RunContinued { run, from_run, carried }
            if *run == new_run && *from_run == old_run && carried.len() == 2
                && carried.iter().all(|c| c.digest.len() == 64))
    });
    assert!(
        ended.is_some() && ended < started && started < continued,
        "{ended:?} {started:?} {continued:?}"
    );
}

#[tokio::test]
async fn a_task_that_reads_a_changed_task_runs_again() {
    let script = Script::default();
    let (old, _, left) = superseded_during_build(&script).await;
    let new = script
        .engine()
        .load_harness_from_str(&V1.replace("Plan the feature.", "Plan it again."))
        .unwrap();
    let continuation = new.continuation(&old, &left, &[]).unwrap();
    assert!(
        continuation.carried.is_empty(),
        "{:?}",
        continuation.carried
    );
    let mut run = new.start_continuation(continuation).unwrap();
    execute(&mut run).await;
    assert_eq!(
        script.asked(),
        [
            "Plan it again.",
            "Build from answer to: Plan it again..",
            "Report v1."
        ]
    );
}

#[tokio::test]
async fn a_continuation_is_checked_before_it_starts() {
    let script = Script::default();
    let (old, _, left) = superseded_during_build(&script).await;
    let v2 = V1.replace("Report v1.", "Report v2.");
    let new = script.engine().load_harness_from_str(&v2).unwrap();
    let continuation = new.continuation(&old, &left, &[]).unwrap();

    // Built for v2, it does not start v3.
    let v3 = script
        .engine()
        .load_harness_from_str(&V1.replace("Report v1.", "Report v3."))
        .unwrap();
    let refused = v3.start_continuation(continuation.clone()).map(|_| ());
    assert!(
        matches!(&refused, Err(CallError::Precondition(why)) if why.contains("built for plan"))
    );

    // A task it carries that is not the plan's is refused with its name.
    let mut forged = continuation;
    forged.carried[0].digest = "0".repeat(64);
    let refused = new.start_continuation(forged).map(|_| ());
    assert!(matches!(&refused, Err(CallError::Precondition(why)) if why.contains("`build`")));

    // The old run's state is read only against the plan it ran.
    let refused = new.continuation(&new, &left, &[]).map(|_| ());
    assert!(
        matches!(&refused, Err(CallError::Precondition(_))),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_start_without_a_continuation_is_a_clean_run() {
    let script = Script::default();
    let (_, _, _) = superseded_during_build(&script).await;
    let new = script
        .engine()
        .load_harness_from_str(&V1.replace("Report v1.", "Report v2."))
        .unwrap();
    let mut run = new.start(json!({})).unwrap();
    let outcome = execute(&mut run).await;
    assert!(carried(&outcome.trace).is_empty());
    assert_eq!(script.asked().len(), 3, "every task runs");
}

/// A host that keeps the latest checkpoint a run hands over resumes a run
/// that was killed from there: finished tasks are not asked again.
#[tokio::test]
async fn the_latest_step_checkpoint_resumes_a_killed_run_past_its_finished_tasks() {
    let script = Script::default();
    let harness = script.engine().load_harness_from_str(V1).unwrap();
    let latest: Arc<Mutex<Option<HarnessCheckpoint>>> = Arc::default();
    let sink = Arc::clone(&latest);
    let mut run = harness
        .start(json!({}))
        .unwrap()
        .on_checkpoint(move |checkpoint| *sink.lock().unwrap() = Some(checkpoint));
    // The run is suspended as `report` is asked: what the host kept by then
    // is all a killed host would have.
    let stop = sven_sdk::CancelToken::new();
    *script.suspend_at_report.lock().unwrap() = Some(stop.clone());
    tokio::time::timeout(
        Duration::from_secs(60),
        run.execute(RunOptions::new().suspend_on(stop)),
    )
    .await
    .expect("the run stops")
    .expect("an outcome");
    let kept = latest.lock().unwrap().clone().expect("steps were kept");
    script.asked();

    let mut resumed = harness.resume(kept).expect("it resumes");
    let outcome = execute(&mut resumed).await;

    assert!(outcome.result.is_some(), "{:?}", outcome.trace.last());
    assert_eq!(
        script.asked(),
        ["Report v1."],
        "plan and build were finished when the step was kept"
    );
}
