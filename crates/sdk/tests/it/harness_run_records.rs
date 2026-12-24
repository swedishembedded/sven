// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a run whose host holds its end journals everything but its
//! `run_ended`, which the host takes once the run executed, with the run's
//! records (its trajectory and its audit log) to keep and name in it.
//!
//! Swedish Embedded AB implements solutions for keeping complete, verifiable
//! records of agent runs, for its clients. If your team needs expertise in
//! auditable agent execution then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::sync::Arc;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::journal::{read, Body, Journal, RunConclusion as Ended, Writer};
use sven_sdk::{Engine, RunConclusion, RunOptions};

const GREET: &str = r#"
api_version: "2"
name: greet
execution: { limits: { model_turns: 4 } }
workflow:
  - name: ask
    model_only: true
    task: "Name one word."
"#;

#[tokio::test]
async fn a_held_end_is_left_to_the_host_with_the_runs_records() {
    let provider = Arc::new(ScriptedMockProvider::new(vec![vec![
        ResponseEvent::TextDelta("resilience".into()),
        ResponseEvent::Done,
    ]]));
    let engine = Engine::builder()
        .model_provider(provider as Arc<_>)
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();

    let mut run = engine
        .load_harness_from_str(GREET)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .with_scratchpad(scratch.path().join("run"))
        .with_journal(journal)
        .hold_run_end();
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);

    let entries = read(dir.path(), "conv").unwrap();
    assert!(
        entries.iter().all(|e| e.body.kind() != "run_ended"),
        "the end is the host's to write"
    );
    let end = run.take_run_end().expect("the held end");
    assert!(matches!(
        end,
        Body::RunEnded {
            conclusion: Ended::Completed,
            ..
        }
    ));
    assert!(run.take_run_end().is_none(), "taken once");

    let records = run.records();
    let trajectory: serde_json::Value =
        serde_json::from_slice(&records.trajectory.expect("a trajectory")).unwrap();
    assert!(trajectory.get("steps").is_some(), "{trajectory}");
    let audit = records.audit.expect("an audit log");
    assert!(!audit.is_empty(), "the run's kernel audited its episode");
}
