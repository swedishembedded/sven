// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the prompt every model request was served rebuilds from the
//! trajectory, also across a compaction.
//!
//! Six files are read one tool call at a time through a window that holds
//! about three of them, so the conversation is compacted on the way, and the
//! agent is asked again afterwards. Every request the model received records
//! the digest of exactly what it received; rebuilt from the trajectory alone
//! (the users' words, the replies, the results the model was shown, the
//! system prompt and tools where they changed, what each rewrite kept and
//! what replaced the rest) every request's prompt digests the same, and the
//! strict validator accepts the trajectory.
//!
//! Swedish Embedded AB implements agent trajectories from which the exact
//! prompt of every model request can be rebuilt, for its clients. If your
//! team needs expertise in reproducible agent training data you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use sven_model::served::ServedParts;
use sven_model::{CompletionRequest, MessageContent, ModelProvider, ResponseEvent, ResponseStream};
use sven_sdk::config::Config;
use sven_sdk::tool::{ApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput};
use sven_sdk::Engine;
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
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {"n": {"type": "integer"}}})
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
        let filler = "lorem ipsum dolor sit amet ".repeat(110);
        ToolOutput::ok(&call.id, format!("FILE {n}\n{filler}"))
    }
}

/// Reads the files in order, writes notes when asked for them, then answers.
struct Reader {
    requests: Arc<Mutex<Vec<CompletionRequest>>>,
}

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
        let calls = req
            .messages
            .iter()
            .filter(|m| matches!(m.content, MessageContent::ToolCall { .. }))
            .count();
        let fork = is_fork(&req);
        self.requests.lock().unwrap().push(req);
        // The calls the conversation still shows are not the files read: a
        // compaction folded the earlier ones into notes. The ids say how far
        // it got.
        let read: HashSet<usize> = self
            .requests
            .lock()
            .unwrap()
            .iter()
            .flat_map(|r| r.messages.iter())
            .filter_map(|m| match &m.content {
                MessageContent::ToolCall { tool_call_id, .. } => {
                    tool_call_id.strip_prefix("call-")?.parse().ok()
                }
                _ => None,
            })
            .collect();
        let events = if fork {
            vec![
                ResponseEvent::TextDelta(format!("NOTES. {calls} calls so far.")),
                ResponseEvent::Done,
            ]
        } else if read.len() < FILES {
            let n = read.len();
            vec![
                ResponseEvent::ThinkingDelta(format!("file {n} next")),
                ResponseEvent::ToolCall {
                    index: 0,
                    id: format!("call-{n}"),
                    name: "read_file".into(),
                    arguments: format!("{{\"n\": {n}}}"),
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

#[tokio::test]
async fn every_request_s_served_prompt_rebuilds_from_the_trajectory() {
    let requests = Arc::new(Mutex::new(Vec::new()));
    let engine = Engine::builder()
        .config(Config::default())
        .model_provider(Arc::new(Reader {
            requests: Arc::clone(&requests),
        }))
        .tool(Arc::new(ReadFile))
        .build()
        .expect("an engine builds");
    let mut agent = engine.agent("agent");
    agent
        .send("Read files 0..5 in order.")
        .await
        .expect("an outcome");
    agent.send("Anything else?").await.expect("an outcome");

    let served: Vec<String> = requests
        .lock()
        .unwrap()
        .iter()
        .filter(|r| !is_fork(r))
        .map(|r| ServedParts::of(&r.messages, &r.tools).sha256)
        .collect();
    assert!(
        requests.lock().unwrap().iter().any(is_fork),
        "the window forced no compaction"
    );

    let trajectory = agent.trajectory();
    let rebuilt = rebuild_served_prompts(&trajectory);
    let recorded: Vec<String> = rebuilt.iter().map(|r| r.recorded.clone()).collect();
    assert_eq!(
        recorded, served,
        "every request records the digest of exactly what the model received"
    );
    for request in &rebuilt {
        assert!(
            request.matches(),
            "the prompt of the request on step {} rebuilds: {:?}",
            request.step_id,
            request.rebuilt
        );
    }
    let json = serde_json::to_value(&trajectory).unwrap();
    assert!(
        json["steps"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["extra"]["sven"]["rewritten"] == "history"
                && s["extra"]["sven"]["replacement"].is_array()),
        "the compaction's rewrite records what replaced the history"
    );
    atif::validate::validate_trajectory_strict(&trajectory)
        .expect("a trajectory of this build passes the strict validator");
}
