// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the prompt every request of a harness run was served rebuilds from
//! its trajectories, also after the conversation was compacted.
//!
//! A task reads six files one call at a time through a window that holds about
//! three of them, so its conversation is compacted on the way. The same task
//! is run once as the harness's own work and once delegated to a child. Each
//! conversation records what its compaction rewrote, so the prompts rebuild
//! and the strict validator accepts the run's trajectory, its conversations
//! and its children.
//!
//! Swedish Embedded AB implements agent trajectories from which the exact
//! prompt of every model request can be rebuilt, for its clients. If your
//! team needs expertise in reproducible agent training data you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use sven_harness_spec::HarnessBundle;
use sven_model::{CompletionRequest, MessageContent, ModelProvider, ResponseEvent, ResponseStream};
use sven_sdk::tool::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};
use sven_sdk::{Engine, RunOptions};
use sven_session_store::served_prompt::rebuild_served_prompts;

const FILES: usize = 6;

struct ReadFile;

#[async_trait::async_trait]
impl Tool for ReadFile {
    fn name(&self) -> &str {
        "read_file"
    }
    fn description(&self) -> &str {
        "Reads file n."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {"n": {"type": "integer"}}})
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let n = call.args["n"].as_u64().unwrap_or(0);
        let filler = "lorem ipsum dolor sit amet ".repeat(110);
        ToolOutput::ok(&call.id, format!("FILE {n}\n{filler}"))
    }
}

/// Reads the files in order, writes notes when asked for them, then answers.
struct Reader;

fn is_fork(req: &CompletionRequest) -> bool {
    req.messages
        .last()
        .and_then(|m| m.as_text())
        .is_some_and(|t| t == sven_turn::COMPACTION_PROMPT)
}

#[async_trait::async_trait]
impl ModelProvider for Reader {
    fn name(&self) -> &str {
        "reader"
    }
    fn model_name(&self) -> &str {
        "reader"
    }
    fn catalog_context_window(&self) -> Option<u32> {
        Some(6000)
    }
    fn catalog_max_output_tokens(&self) -> Option<u32> {
        Some(6000)
    }
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        let fork = is_fork(&req);
        let read: HashSet<usize> = req
            .messages
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolCall { tool_call_id, .. } => {
                    tool_call_id.strip_prefix("call-")?.parse().ok()
                }
                _ => None,
            })
            .collect();
        // A compaction folded the earlier calls into notes: the next file is
        // the one after the highest call the conversation still shows, or the
        // notes' own count.
        let notes = req.messages.iter().find_map(|m| {
            let text = m.as_text()?;
            text.strip_prefix("NOTES. ")?
                .split_whitespace()
                .next()?
                .parse::<usize>()
                .ok()
        });
        let next = read
            .iter()
            .max()
            .map_or(0, |highest| highest + 1)
            .max(notes.unwrap_or(0));
        let events = if fork {
            let calls = req
                .messages
                .iter()
                .filter(|m| matches!(m.content, MessageContent::ToolCall { .. }))
                .count()
                + notes.unwrap_or(0);
            vec![
                ResponseEvent::TextDelta(format!("NOTES. {calls} calls so far.")),
                ResponseEvent::Done,
            ]
        } else if next < FILES {
            vec![
                ResponseEvent::ToolCall {
                    index: 0,
                    id: format!("call-{next}"),
                    name: "read_file".into(),
                    arguments: format!("{{\"n\": {next}}}"),
                },
                ResponseEvent::Done,
            ]
        } else {
            vec![
                ResponseEvent::TextDelta("all read".into()),
                ResponseEvent::Done,
            ]
        };
        Ok(Box::pin(futures::stream::iter(
            events.into_iter().map(Ok::<_, anyhow::Error>),
        )))
    }
}

const OWN_WORK: &str = r#"
api_version: "2"
name: reads
capabilities: [ReadFile]
execution: { limits: { model_turns: 20, tool_calls: 20 } }
agent: { tools: [read_file] }
workflow:
  - name: work
    task: Read files 0..5 in order.
"#;

const PARENT: &str = r#"
api_version: "2"
name: parent
capabilities: [SpawnChild, ReadFile]
imports: { worker: ./worker.yaml }
execution: { limits: { model_turns: 20, delegate_depth: 2 } }
workflow:
  - name: down
    use: worker
"#;

const WORKER: &str = r#"
api_version: "2"
name: worker
capabilities: [ReadFile]
agent: { tools: [read_file] }
execution: { limits: { model_turns: 20, tool_calls: 20 } }
workflow:
  - name: work
    task: Read files 0..5 in order.
"#;

fn engine() -> Engine {
    Engine::builder()
        .model_provider(Arc::new(Reader) as Arc<_>)
        .tool(Arc::new(ReadFile))
        .build()
        .expect("an engine builds")
}

async fn run_of(document: String) -> sven_sdk::HarnessRun {
    let harness = engine()
        .load_harness_from_str(&document)
        .expect("the harness loads");
    let mut run = harness.start(json!({})).expect("starts");
    let outcome = tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    assert!(
        matches!(&outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    run
}

fn assert_rebuilds(name: &str, trajectory: &atif::Trajectory) {
    let json = serde_json::to_value(trajectory).unwrap();
    assert!(
        json["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["extra"]["context_management"].is_object()),
        "{name}: the window forced no compaction"
    );
    assert!(
        json["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["extra"]["sven"]["rewritten"] == "history"
                && s["extra"]["sven"]["replacement"].is_array()),
        "{name}: the compaction's rewrite records what replaced the history"
    );
    for request in rebuild_served_prompts(trajectory) {
        assert!(
            request.matches(),
            "{name}: the prompt of the request on step {} rebuilds",
            request.step_id
        );
    }
    atif::validate::validate_trajectory_strict(trajectory)
        .unwrap_or_else(|e| panic!("{name}: the strict validator refuses it: {e:?}"));
}

#[tokio::test]
async fn a_harness_runs_own_conversations_rebuild_after_a_compaction() {
    let run = run_of(OWN_WORK.to_string()).await;
    let conversations = run.conversations().expect("an executed run has them");
    assert!(!conversations.is_empty());
    for (name, trajectory) in &conversations {
        assert_rebuilds(name, trajectory);
    }
}

#[tokio::test]
async fn a_delegated_childs_conversation_rebuilds_after_a_compaction() {
    let package = HarnessBundle {
        document: PARENT.to_string(),
        imports: BTreeMap::from([("worker.yaml".to_string(), WORKER.to_string())]),
        ..Default::default()
    };
    let run = run_of(serde_yaml::to_string(&package).expect("serializes")).await;
    let trajectory = run.trajectory().expect("an executed run has one");
    let children = trajectory.subagent_trajectories.as_ref().expect("a child");
    assert_eq!(children.len(), 1);
    assert_rebuilds("child", &children[0]);
}
