// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for following one request through
// every agent it delegates to for its clients. If your team needs expertise
// in distributed tracing of multi-agent systems then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec: a sub-agent the `task` tool starts runs as a stage of the turn that
//! called it, and is handed a child of the turn's trace context; outside a
//! traced turn it is started exactly as before.

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::json;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_turn::trace::{Outcome, Stage, TurnTrace};
use sven_vocab::TraceContext;

use crate::task_tool::runner::ChildRunner;
use crate::task_tool::tests::make_task;
use crate::task_tool::SpawnArgs;

/// A child that only reports the context it was handed.
#[derive(Default)]
struct Handed(std::sync::Mutex<Vec<Option<TraceContext>>>);

#[async_trait]
impl ChildRunner for Handed {
    async fn run(&self, args: SpawnArgs) -> ToolOutput {
        self.0.lock().unwrap().push(args.trace.clone());
        ToolOutput::ok(&args.call_id, "finished")
    }
}

async fn delegate(trace: &TurnTrace) -> Vec<Option<TraceContext>> {
    let runner = Arc::new(Handed::default());
    let task = make_task()
        .with_runner(runner.clone())
        .with_trace(trace.clone());
    let call = ToolCall {
        id: "c".into(),
        name: "task".into(),
        args: json!({"prompt": "list the files of src", "mode": "research"}),
    };
    assert!(!task.execute(&call).await.is_error);
    let handed = runner.0.lock().unwrap().clone();
    handed
}

#[tokio::test]
async fn a_sub_agent_is_handed_a_child_of_the_turns_context_and_recorded() {
    let trace = TurnTrace::default();
    let turn = trace.open_turn(None);
    let turn_context = turn.context().unwrap().clone();

    let handed = delegate(&trace).await;
    turn.finish(Outcome::Ok);

    let child = handed[0].as_ref().expect("the child is given a context");
    assert_eq!(child.trace_id(), turn_context.trace_id());
    assert_ne!(child.span_id(), turn_context.span_id());
    let records = trace.records();
    let run = records.iter().find(|r| r.stage == Stage::SubAgent).unwrap();
    assert_eq!(run.span_id, child.span_id());
    assert_eq!(
        run.parent_span_id.as_deref(),
        Some(turn_context.span_id().as_str())
    );
    assert_eq!(run.outcome, Outcome::Ok);
}

#[tokio::test]
async fn outside_a_traced_turn_a_sub_agent_is_started_without_a_context() {
    let trace = TurnTrace::default();
    assert_eq!(delegate(&trace).await, vec![None]);
    assert!(trace.records().is_empty());
}
