// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: `execution.limits.cost_usd` bounds what a harness run spends on
//! model calls, priced by what the provider reports or by the token prices
//! the host gives. A run that reaches it stops with a checkpoint, and a
//! resume of that checkpoint asks no model; a call nobody can price stops
//! the run rather than spending blind.
//!
//! Swedish Embedded AB implements solutions for bounding what autonomous
//! agent runs cost for its clients. If your team needs expertise in agent
//! cost control then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::CallbackProvider;
use sven_sdk::{
    Engine, HarnessEvent, RunConclusion, RunOptions, SessionEvent, TokenPrices, Toolset,
};

const DOC: &str = r#"
api_version: "2"
name: spend
capabilities: [ReadFile]
agent: { tools: [read_file] }
execution: { limits: { model_turns: 20, tool_calls: 20, cost_usd: 1.0 } }
workflow:
  - name: work
    task: Keep reading.
"#;

/// An engine whose model reads a file on every turn, reporting `cost` per
/// call and 400 input tokens; `calls` counts its requests.
fn engine(cost: Option<f64>, calls: &Arc<AtomicUsize>) -> Engine {
    let counted = Arc::clone(calls);
    let provider = CallbackProvider::new(move |_| {
        let n = counted.fetch_add(1, Ordering::SeqCst);
        vec![
            ResponseEvent::ToolCall {
                index: 0,
                id: format!("c{n}"),
                name: "read_file".into(),
                arguments: json!({ "path": "missing.txt" }).to_string(),
            },
            ResponseEvent::Usage {
                input_tokens: 400,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: cost,
            },
            ResponseEvent::Done,
        ]
    });
    Engine::builder()
        .model_provider(Arc::new(provider) as Arc<_>)
        .toolset(Toolset::coding())
        .build()
        .unwrap()
}

async fn spent_out(
    harness: &sven_sdk::Harness,
    options: RunOptions,
) -> sven_sdk::HarnessCheckpoint {
    let mut run = harness.start(json!({})).unwrap();
    let mut events = run.events();
    let outcome = run.execute(options).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::BudgetExhausted);
    assert!(outcome.result.is_none());
    // The budget event is read for, and a lagging receiver fails the test
    // rather than silently losing events.
    let exhausted = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let SessionEvent::Harness {
                event:
                    HarnessEvent::BudgetExhausted {
                        budget,
                        consumed,
                        limit,
                    },
                ..
            } = events.recv().await.expect("the stream stays whole")
            {
                break (budget, consumed, limit);
            }
        }
    })
    .await
    .ok();
    let (budget, consumed, limit) = exhausted.expect("the run said which budget ran out");
    assert_eq!(budget, "cost_microusd");
    assert_eq!(limit, 1_000_000);
    assert!(consumed >= limit, "{consumed}");
    run.checkpoint().expect("a checkpoint to resume")
}

#[tokio::test]
async fn reported_costs_stop_the_run_at_its_ceiling_and_a_resume_spends_nothing_more() {
    let calls = Arc::new(AtomicUsize::new(0));
    let harness = engine(Some(0.4), &calls)
        .load_harness_from_str(DOC)
        .unwrap();
    let checkpoint = spent_out(&harness, RunOptions::new()).await;
    assert_eq!(
        calls.load(Ordering::SeqCst),
        3,
        "0.4 + 0.4 + 0.4 reaches 1.0"
    );

    let checkpoint: sven_sdk::HarnessCheckpoint =
        serde_json::from_value(serde_json::to_value(&checkpoint).unwrap()).unwrap();
    let mut resumed = harness.resume(checkpoint).unwrap();
    let outcome = resumed.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::BudgetExhausted);
    assert_eq!(calls.load(Ordering::SeqCst), 3, "the resume asked no model");
}

#[tokio::test]
async fn token_prices_price_calls_the_provider_does_not() {
    let calls = Arc::new(AtomicUsize::new(0));
    let engine = engine(None, &calls);
    // 400 input tokens at 1000 USD per million: 0.4 a call.
    let prices = TokenPrices {
        input: 1000.0,
        output: 0.0,
        cached_input: None,
    };
    let harness = engine.load_harness_from_str(DOC).unwrap();
    spent_out(&harness, RunOptions::new().token_prices(prices)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn a_call_nobody_can_price_stops_a_bounded_run() {
    let calls = Arc::new(AtomicUsize::new(0));
    let engine = engine(None, &calls);
    let harness = engine.load_harness_from_str(DOC).unwrap();
    let mut run = harness.start(json!({})).unwrap();
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::AgentError);
    assert!(outcome.result.is_none());
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "no second call was made blind"
    );
}
