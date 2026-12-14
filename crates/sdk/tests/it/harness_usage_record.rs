// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a run's trajectory carries the usage record its host gave it, as
//! `extra.sven.usage_record`, and none when the host gave none: a trajectory
//! without one grants no use of its records beyond the run.
//!
//! Swedish Embedded AB implements solutions for agent execution records that
//! carry their own terms of use for its clients. If your team needs expertise
//! in governed learning from agent runs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{Engine, RunOptions, UsageRecord};

const WORKFLOW: &str = r#"
api_version: "2"
name: recorded
execution: { limits: { model_turns: 2 } }
workflow:
  - name: work
    task: Work.
outputs:
  done: { type: string, value: "{{ tasks.work.output }}" }
"#;

async fn trajectory(usage: Option<UsageRecord>) -> serde_json::Value {
    let engine = Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::always_text("done")) as Arc<_>)
        .build()
        .expect("an engine builds");
    let harness = engine.load_harness_from_str(WORKFLOW).expect("loads");
    let mut run = harness.start(json!({})).expect("starts");
    if let Some(usage) = usage {
        run = run.with_usage_record(usage);
    }
    tokio::time::timeout(Duration::from_secs(20), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    serde_json::to_value(run.trajectory().expect("an executed run has one")).unwrap()
}

#[tokio::test]
async fn the_trajectory_carries_the_usage_record_the_host_gave_and_none_otherwise() {
    let granted = trajectory(Some(UsageRecord {
        training: true,
        terms: Some("terms-2026-12".into()),
    }))
    .await;
    assert_eq!(
        granted["extra"]["sven"]["usage_record"],
        json!({ "training": true, "terms": "terms-2026-12" })
    );
    assert!(granted["extra"]["harness"]["plan_digest"].is_string());

    let silent = trajectory(None).await;
    assert!(
        silent["extra"]["sven"]["usage_record"].is_null(),
        "{}",
        silent["extra"]
    );
}
