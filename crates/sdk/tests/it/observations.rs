// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose recorded runs can be
// learned from exactly as the model lived them, for its clients. If your team
// needs expertise in agent trajectories as training data then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Spec: a step's observation is what the model was shown.
//!
//! The model is shown a tool's whole output, and a failure is framed
//! as `error: ...` before the model reads it. A trainer that learns from a
//! trajectory needs the text the model reacted to, so every observation result
//! equals the tool message of the next request; the tool's own output stays
//! beside it (`extra.sven.raw_output`) where it differs, and a failed call,
//! including one the gate refused, is marked `extra.is_error: true`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_model::{CompletionRequest, MessageContent, ResponseEvent, Role};
use sven_model_mock::CallbackProvider;
use sven_sdk::atif::{validate_trajectory, ObservationEntry};
use sven_sdk::tool::{
    ApprovalPolicy as ToolApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput,
};
use sven_sdk::{ApprovalPolicy, Engine, HumanGate};

/// A tool whose result is fixed: `long` overruns the history's cap, `fail`
/// reports a failure, `deploy` is one the gate refuses.
struct Fixed {
    name: &'static str,
    capability: ToolCapability,
}

#[async_trait::async_trait]
impl Tool for Fixed {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "A tool with a fixed result."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }
    fn default_policy(&self) -> ToolApprovalPolicy {
        ToolApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        self.capability
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        match self.name {
            "long" => ToolOutput::ok(&call.id, "a line of output\n".repeat(400)),
            "whole" => ToolOutput::ok(&call.id, whole_output()),
            "fail" => ToolOutput::err(&call.id, "no such file"),
            _ => ToolOutput::ok(&call.id, "deployed"),
        }
    }
}

/// Some 60 KB, with what matters most at the end.
fn whole_output() -> String {
    format!("{}the decision", "a line of output\n".repeat(3500))
}

fn call(index: u32, id: &str, name: &str) -> ResponseEvent {
    ResponseEvent::ToolCall {
        index,
        id: id.into(),
        name: name.into(),
        arguments: "{}".into(),
    }
}

/// The tool messages of `request`, by call id.
fn tool_messages(request: &CompletionRequest) -> Vec<(String, String)> {
    request
        .messages
        .iter()
        .filter(|m| m.role == Role::Tool)
        .filter_map(|m| match &m.content {
            MessageContent::ToolResult {
                tool_call_id,
                content,
            } => Some((tool_call_id.clone(), content.to_string())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn every_observation_equals_the_tool_message_the_next_request_carried() {
    let requests: Arc<Mutex<Vec<CompletionRequest>>> = Arc::default();
    let seen = Arc::clone(&requests);
    let provider = CallbackProvider::new(move |request| {
        let mut seen = seen.lock().expect("requests");
        seen.push(request.clone());
        match seen.len() {
            1 => vec![
                call(0, "c_long", "long"),
                call(1, "c_fail", "fail"),
                call(2, "c_deploy", "deploy"),
                ResponseEvent::Done,
            ],
            _ => vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done],
        }
    });
    let engine = Engine::builder()
        .config(sven_sdk::config::Config::default())
        .model_provider(Arc::new(provider))
        .tool(Arc::new(Fixed {
            name: "long",
            capability: ToolCapability::ReadFile,
        }))
        .tool(Arc::new(Fixed {
            name: "fail",
            capability: ToolCapability::ReadFile,
        }))
        .tool(Arc::new(Fixed {
            name: "deploy",
            capability: ToolCapability::ExecuteShell,
        }))
        .approvals(ApprovalPolicy::Manual)
        .human_gates(|gate| match gate {
            HumanGate::Approval {
                capability,
                reply_tx,
                ..
            } => {
                let _ = reply_tx.send(capability != ToolCapability::ExecuteShell);
            }
            HumanGate::Question { reply_tx, .. } => {
                let _ = reply_tx.send(String::new());
            }
        })
        .build()
        .expect("an engine builds");
    let mut agent = engine.agent("agent");
    let mut events = agent.events();
    tokio::time::timeout(Duration::from_secs(20), agent.send("go"))
        .await
        .expect("the run ends")
        .expect("an outcome");

    let trajectory = agent.trajectory();
    assert_eq!(validate_trajectory(&trajectory), Ok(()));
    let results: Vec<&ObservationEntry> = trajectory
        .steps
        .iter()
        .filter_map(|s| s.observation.as_ref())
        .flat_map(|o| &o.results)
        .collect();
    let shown = tool_messages(&requests.lock().expect("requests")[1]);
    assert_eq!(shown.len(), 3, "{shown:?}");
    for (call_id, text) in &shown {
        let result = results
            .iter()
            .find(|r| r.source_call_id.as_deref() == Some(call_id.as_str()))
            .unwrap_or_else(|| panic!("no observation for {call_id}"));
        let content = serde_json::to_value(&result.content).expect("serializes");
        assert_eq!(content, serde_json::json!(text), "{call_id}");
    }
    // A surface that folds its record from events (the terminal, a headless
    // step streamed while the turn runs) is told the same text.
    let mut told = Vec::new();
    while let Some(Some(event)) = futures::FutureExt::now_or_never(events.recv()) {
        if let sven_vocab::SessionEvent::ResultShown { call_id, shown, .. } = event.event {
            told.push((call_id, shown));
        }
    }
    told.sort();
    let mut expected = shown.clone();
    expected.sort();
    assert_eq!(told, expected, "the events say what the model was shown");
    let by_id = |id: &str| {
        *results
            .iter()
            .find(|r| r.source_call_id.as_deref() == Some(id))
            .expect("a result")
    };
    assert!(!by_id("c_long").is_error());
    assert_eq!(
        by_id("c_long").raw_output(),
        None,
        "a result shown whole has no second copy"
    );
    assert!(by_id("c_fail").is_error());
    assert_eq!(by_id("c_fail").raw_output(), Some("no such file"));
    assert!(by_id("c_deploy").is_error(), "a refused call failed");

    // The marks survive suspend and resume.
    let state = serde_json::to_string(agent.state()).expect("the state serializes");
    let resumed = engine
        .resume(serde_json::from_str(&state).expect("the state reads"))
        .expect("it resumes");
    assert_eq!(resumed.trajectory().steps, trajectory.steps);
}

#[tokio::test]
async fn a_long_result_reaches_the_model_whole() {
    let requests: Arc<Mutex<Vec<CompletionRequest>>> = Arc::default();
    let seen = Arc::clone(&requests);
    let provider = CallbackProvider::new(move |request| {
        let mut seen = seen.lock().expect("requests");
        seen.push(request.clone());
        match seen.len() {
            1 => vec![call(0, "c_whole", "whole"), ResponseEvent::Done],
            _ => vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done],
        }
    });
    let engine = Engine::builder()
        .config(sven_sdk::config::Config::default())
        .model_provider(Arc::new(provider))
        .tool(Arc::new(Fixed {
            name: "whole",
            capability: ToolCapability::ReadFile,
        }))
        .build()
        .expect("an engine builds");
    let mut agent = engine.agent("agent");
    tokio::time::timeout(Duration::from_secs(20), agent.send("go"))
        .await
        .expect("the run ends")
        .expect("an outcome");

    let shown = tool_messages(&requests.lock().expect("requests")[1]);
    assert_eq!(shown, [("c_whole".to_string(), whole_output())]);
}
