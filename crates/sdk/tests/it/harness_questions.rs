// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a question the agent of a harness task asks goes where the
//! question of an engine's agent goes - to the engine's person, who answers
//! it on the spot, or, with nobody to ask, it is answered at once saying so
//! and the run goes on.
//!
//! Swedish Embedded AB implements human-in-the-loop agent workflows for its
//! clients. If your team needs expertise in programmable agent runs that
//! consult people then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use serde_json::json;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{Engine, EngineBuilder, HumanGate, RunConclusion, RunOptions, Toolset};

const ASKS: &str = r#"
api_version: "2"
name: asks
capabilities: [ReadFile]
agent: { tools: [ask_question] }
execution: { limits: { model_turns: 4, tool_calls: 2 } }
workflow:
  - name: choose
    task: Choose a framework.
"#;

/// A model that asks which framework to use, then says it is done.
fn asking_model() -> Arc<ScriptedMockProvider> {
    let ask = json!({
        "questions": [{"prompt": "Which framework?", "options": ["Axum", "Actix"]}]
    });
    Arc::new(ScriptedMockProvider::tool_then_text(
        "q1",
        "ask_question",
        ask.to_string(),
        "done",
    ))
}

/// Runs the asking harness on `builder` to its end on a bounded clock and
/// returns its conclusion and what the model was sent after the question.
async fn run(builder: EngineBuilder, model: &ScriptedMockProvider) -> (RunConclusion, String) {
    let engine = builder
        .toolset(Toolset::research())
        .build()
        .expect("an engine builds");
    let harness = engine.load_harness_from_str(ASKS).expect("loads");
    let mut run = harness.start(json!({})).expect("inputs check out");
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        run.execute(RunOptions::new()),
    )
    .await
    .expect("the run never waits for a person")
    .expect("an outcome");
    let told = format!("{:?}", model.last_request.lock().unwrap());
    (outcome.conclusion, told)
}

#[tokio::test]
async fn the_engines_person_answers_a_harness_agents_question() {
    let model = asking_model();
    let builder = Engine::builder()
        .model_provider(Arc::clone(&model) as Arc<_>)
        .human_gates(|gate| {
            if let HumanGate::Question { prompt, reply_tx } = gate {
                assert!(prompt.contains("Which framework?") && prompt.contains("Axum"));
                let _ = reply_tx.send("Axum, please".into());
            }
        });

    let (conclusion, told) = run(builder, &model).await;

    assert_eq!(conclusion, RunConclusion::Success);
    assert!(told.contains("Axum, please"), "{told}");
}

#[tokio::test]
async fn with_nobody_to_ask_a_harness_agents_question_is_answered_at_once() {
    let model = asking_model();
    let builder = Engine::builder().model_provider(Arc::clone(&model) as Arc<_>);

    let (conclusion, told) = run(builder, &model).await;

    assert_eq!(conclusion, RunConclusion::Success);
    assert!(told.contains("No user is available"), "{told}");
}
