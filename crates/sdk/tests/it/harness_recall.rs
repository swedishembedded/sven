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
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sven_model::{CompletionRequest, MessageContent, ModelProvider, ResponseEvent, ResponseStream};
use sven_sdk::journal::{read, Body, CommandOutputs, Journal, JournalReader, Writer};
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
struct Probe {
    ran: Arc<AtomicUsize>,
    /// Where the first probe keeps its whole output, when the journal has to
    /// wait for it.
    late: Option<CommandOutputs>,
}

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
        self.ran.fetch_add(1, Ordering::SeqCst);
        let filler = "noise ".repeat(700);
        let mut output = ToolOutput::ok(
            &call.id,
            format!("PROBE-{n} reading: {}.7 volts\n{filler}", 41 + n),
        );
        if let Some(outputs) = self.late.as_ref().filter(|_| n == 0) {
            let whole = format!("{FIRST_OUTPUT}\n{}", "noise ".repeat(20_000));
            let writer = outputs.open(&call.id, "probe").expect("an open journal");
            writer.write(whole.into_bytes(), ());
            let mut record = sven_vocab::ResultRecord::default();
            writer.finish().attach(&mut record);
            output.record = Some(Box::new(record));
        }
        output
    }
}

/// Probes in the first step, recalls in the second: the second step is told
/// apart by its task text.
struct Scripted {
    forks: Arc<AtomicUsize>,
    probes_asked: AtomicUsize,
    /// Told when it asks to recall the first probe's output: the journal,
    /// late until then, catches up while the recall waits for it.
    recalling: Sender<()>,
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
                let _ = self.recalling.send(());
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
    recalls_the_first_probe(false).await;
}

/// The journal is written beside the run, and can be late: a long output has
/// to be on disk before the result that names it. A result the model has been
/// shown is recalled all the same, and never said to be missing. Here the
/// first probe's output is not on disk until the model asks to recall it, and
/// the recall waits for it to arrive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_result_is_recalled_although_the_journal_does_not_have_it_yet() {
    recalls_the_first_probe(true).await;
}

async fn recalls_the_first_probe(late: bool) {
    let probes = Arc::new(AtomicUsize::new(0));
    let forks = Arc::new(AtomicUsize::new(0));
    let (recalling, journal_gate) = std::sync::mpsc::channel();
    let journal_gate = Mutex::new(Some(journal_gate));
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();
    let outputs = journal.command_outputs().measuring(move |_| {
        // The journal stays late until the model asks to recall the output (or
        // the run is over and the sender is gone). Held longer, until the
        // recall's answer reached the model, the recall would wait for a
        // journal that waits for it.
        if let Some(gate) = journal_gate.lock().unwrap().take() {
            let _ = gate.recv();
        }
        Ok(u64::MAX)
    });
    let engine = Engine::builder()
        .model_provider(Arc::new(Scripted {
            forks: Arc::clone(&forks),
            probes_asked: AtomicUsize::new(0),
            recalling,
        }))
        .tool(Arc::new(Probe {
            ran: Arc::clone(&probes),
            late: late.then_some(outputs),
        }))
        .build()
        .unwrap();

    let mut run = engine
        .load_harness_from_str(LOOP)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .with_journal(journal);
    // A guard only: the journal is written once the recall is asked for, and
    // the recall waits for it (`WRITTEN_WITHIN`).
    let outcome = tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run does not wait for the late journal")
        .unwrap();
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
        } if call_id == "recall-1" => {
            let kept = JournalReader::new(dir.path(), "conv").kept(output);
            Some((*is_error, format!("{:?}", kept.unwrap())))
        }
        _ => None,
    });
    let (is_error, output) = recalled.expect("the recall's result is journaled");
    assert!(!is_error, "recall failed: {output}");
    assert!(output.contains(FIRST_OUTPUT), "{output}");
}
