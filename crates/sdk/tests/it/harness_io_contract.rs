// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a run left without an optional input reads its default (`null`
//! without one); a run whose `json` input fails its schema is refused before
//! anything starts, naming the input; a returned `json` output that fails its
//! schema fails the run with `invalid_output`.
//!
//! Swedish Embedded AB implements solutions for typed, validated contracts
//! between agent workflows and the systems that call them for its clients.
//! If your team needs expertise in reliable agent interfaces then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{Engine, RunOptions};

const WORKFLOW: &str = r#"
api_version: "2"
name: contract
inputs:
  fields: { type: json, schema: { type: array, items: { type: string } } }
  pages: { type: number, default: 3 }
  notes: { type: string, required: false }
outputs:
  pages: { type: number, value: "{{ inputs.pages }}" }
  answer: { type: json, value: "{{ tasks.work.output }}", schema: { type: object, required: [field] } }
execution: { limits: { model_turns: 2 } }
workflow:
  - name: work
    task: "Extract {{ inputs.fields }}."
    model_only: true
    schema: { type: object }
"#;

async fn run(answer: &str, inputs: Value) -> Result<sven_sdk::HarnessOutcome, String> {
    let engine = Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::always_text(answer)) as Arc<_>)
        .build()
        .expect("an engine builds");
    let harness = engine.load_harness_from_str(WORKFLOW).expect("loads");
    let mut run = harness.start(inputs).map_err(|e| e.to_string())?;
    Ok(
        tokio::time::timeout(Duration::from_secs(20), run.execute(RunOptions::new()))
            .await
            .expect("the run ends")
            .expect("an outcome"),
    )
}

#[tokio::test]
async fn an_optional_input_left_out_takes_its_default() {
    let outcome = run(r#"{"field": "total"}"#, json!({ "fields": ["total"] }))
        .await
        .expect("starts");
    let Some(Ok(value)) = &outcome.result else {
        panic!("{:?}", outcome.result);
    };
    assert_eq!(value["pages"], json!(3), "{value}");
}

#[tokio::test]
async fn an_input_that_fails_its_schema_is_refused_before_the_run() {
    let refused = run("{}", json!({ "fields": [1, 2] }))
        .await
        .expect_err("refused");
    assert!(
        refused.contains("`fields`") && refused.contains("schema"),
        "{refused}"
    );
    let refused = run("{}", json!({})).await.expect_err("refused");
    assert!(refused.contains("missing input `fields`"), "{refused}");
}

#[tokio::test]
async fn an_output_that_fails_its_schema_fails_the_run() {
    let outcome = run(r#"{"other": 1}"#, json!({ "fields": ["total"] }))
        .await
        .expect("starts");
    let Some(Err(failure)) = &outcome.result else {
        panic!("{:?}", outcome.result);
    };
    assert_eq!(failure.code, "invalid_output");
    assert!(failure.message.contains("`answer`"), "{}", failure.message);
}
