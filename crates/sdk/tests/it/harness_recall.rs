// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-002 D-11, CTX-3): the agent steps of a journaled harness run
//! get recall over the run's conversation journal, so every earlier output
//! stays available to the model in a long loop. The first step probes three
//! times through a window that holds about one probe, so its conversation is
//! compacted; the second step, a fresh conversation that never saw the probe,
//! recalls the first probe's output by its call id and gets it back exactly
//! as it was kept, without the probe running again.
//!
//! Swedish Embedded AB implements solutions for agents that can quote exactly
//! what they saw hours ago for its clients. If your team needs expertise in
//! exact recall over long agent loops then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::json;
use sven_model::{CompletionRequest, MessageContent, ModelProvider, ResponseEvent, ResponseStream};
use sven_sdk::journal::{read, Body, Journal, Writer};
use sven_sdk::tool::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};
use sven_sdk::{Engine, RunConclusion, RunOptions};

const LOOP: &str = r#"
api_version: "2"
name: probe-then-quote
capabilities: [ReadFile]
execution: { limits: { model_turns: 40 } }
workflow:
  - name: probe
    task: "Probe three times."
    tools: [probe]
  - name: quote
    task: "Quote the first probe's output exactly."
    tools: [context]
"#;

const FIRST_OUTPUT: &str = "PROBE-0 reading: 41.7 volts";

/// Counts how often it runs, so the test can tell recall from a rerun.
struct Probe(Arc<AtomicUsize>);

#[async_trait::async_trait]
impl Tool for Probe {
    fn name(&self) -> &str {
        "probe"
    }
    fn description(&self) -> &str {
        "Takes one reading."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        json!({"type": "object", "properties": {"n": {"type": "integer"}}})
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn modes(&self) -> &[sven_vocab::AgentMode] {
        &[sven_vocab::AgentMode::Agent]
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let n = call.args["n"].as_u64().unwrap_or(0);
        self.0.fetch_add(1, Ordering::SeqCst);
        let filler = "noise ".repeat(700);
        ToolOutput::ok(
            &call.id,
            format!("PROBE-{n} reading: {}.7 volts\n{filler}", 41 + n),
        )
    }
}

/// Probes in the first step, recalls in the second: the second step is told
/// apart by its task text.
struct Scripted {
    forks: Arc<AtomicUsize>,
    probes_asked: AtomicUsize,
}

fn text_of(req: &CompletionRequest) -> String {
    req.messages
        .iter()
        .map(|m| match &m.content {
            MessageContent::Text(t) => t.clone(),
            MessageContent::ToolResult { content, .. } => format!("{content:?}"),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn call(id: &str, name: &str, args: serde_json::Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: id.into(),
            name: name.into(),
            arguments: args.to_string(),
        },
        ResponseEvent::Done,
    ]
}

#[async_trait::async_trait]
impl ModelProvider for Scripted {
    fn name(&self) -> &str {
        "scripted"
    }
    fn model_name(&self) -> &str {
        "scripted"
    }
    fn catalog_context_window(&self) -> Option<u32> {
        Some(3000)
    }
    fn catalog_max_output_tokens(&self) -> Option<u32> {
        Some(1000)
    }
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        let text = text_of(&req);
        let is_fork = req
            .messages
            .last()
            .and_then(|m| m.as_text())
            .is_some_and(|t| t == sven_turn::COMPACTION_PROMPT);
        let events = if is_fork {
            self.forks.fetch_add(1, Ordering::SeqCst);
            vec![
                ResponseEvent::TextDelta("NOTES: probing goes on.".into()),
                ResponseEvent::Done,
            ]
        } else if text.contains("Quote the first probe") {
            if text.contains(FIRST_OUTPUT) {
                vec![
                    ResponseEvent::TextDelta(FIRST_OUTPUT.into()),
                    ResponseEvent::Done,
                ]
            } else if text.contains("recall-1") {
                vec![
                    ResponseEvent::TextDelta("NOT RECALLED".into()),
                    ResponseEvent::Done,
                ]
            } else {
                call(
                    "recall-1",
                    "context",
                    json!({"action": "recall", "id": "probe-0"}),
                )
            }
        } else {
            // Compaction removes readings from view: the step counts the
            // probes it asked for, not the ones it still sees.
            let n = self.probes_asked.load(Ordering::SeqCst);
            if n < 3 {
                self.probes_asked.fetch_add(1, Ordering::SeqCst);
                call(&format!("probe-{n}"), "probe", json!({"n": n}))
            } else {
                vec![
                    ResponseEvent::TextDelta("probed".into()),
                    ResponseEvent::Done,
                ]
            }
        };
        Ok(Box::pin(futures::stream::iter(
            events.into_iter().map(Ok::<_, anyhow::Error>),
        )))
    }
}

#[tokio::test]
async fn a_later_step_recalls_an_earlier_steps_output_by_id_after_compactions() {
    let probes = Arc::new(AtomicUsize::new(0));
    let forks = Arc::new(AtomicUsize::new(0));
    let engine = Engine::builder()
        .model_provider(Arc::new(Scripted {
            forks: Arc::clone(&forks),
            probes_asked: AtomicUsize::new(0),
        }))
        .tool(Arc::new(Probe(Arc::clone(&probes))))
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();

    let mut run = engine
        .load_harness_from_str(LOOP)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .with_journal(journal);
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success, "{outcome:?}");

    assert!(
        forks.load(Ordering::SeqCst) >= 1,
        "the window forced no compaction"
    );
    assert_eq!(probes.load(Ordering::SeqCst), 3, "recall ran no probe");
    let entries = read(dir.path(), "conv").unwrap();
    let recalled = entries.iter().find_map(|e| match &e.body {
        Body::ToolResult {
            call_id,
            is_error,
            output,
            ..
        } if call_id == "recall-1" => Some((*is_error, format!("{output:?}"))),
        _ => None,
    });
    let (is_error, output) = recalled.expect("the recall's result is journaled");
    assert!(!is_error, "recall failed: {output}");
    assert!(output.contains(FIRST_OUTPUT), "{output}");
}
