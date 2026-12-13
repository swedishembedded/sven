// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//! Spec: the person's sub-agent policy holds for every sub-agent the session
//! starts, whatever the model asks for: the models, the model per mode, and
//! how many run at once (8 unless the person says otherwise).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_vocab::subagents::{Parallel, SubagentPolicy};

use super::{SessionSubagents, SetSubagentPolicyTool};
use crate::task_tool::runner::ChildRunner;
use crate::task_tool::tests::make_task;
use crate::task_tool::SpawnArgs;

fn policy(
    models: Option<&[&str]>,
    per_mode: &[(&str, &str)],
    parallel: Parallel,
) -> SubagentPolicy {
    SubagentPolicy {
        models: models.map(|m| m.iter().map(|s| s.to_string()).collect()),
        mode_models: per_mode
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        max_parallel: parallel,
    }
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

#[test]
fn the_model_asked_for_is_held_to_the_persons_list() {
    let any = SessionSubagents::default();
    assert_eq!(
        any.model_for(s("x/a"), "agent", None, s("x/main")).unwrap(),
        s("x/a")
    );

    let only = SessionSubagents::new(policy(Some(&["x/a", "x/b"]), &[], Parallel::default()));
    let refused = only
        .model_for(s("x/w"), "agent", None, s("x/main"))
        .unwrap_err();
    assert!(refused.contains("x/a, x/b"), "{refused}");
    // Chosen by default and not allowed: the first allowed instead.
    assert_eq!(
        only.model_for(None, "agent", None, s("x/main")).unwrap(),
        s("x/a")
    );
    // Named without its provider, it is the same model.
    assert_eq!(only.model_for(s("b"), "agent", None, None).unwrap(), s("b"));
}

#[test]
fn a_mode_has_its_model_before_a_personas_and_the_sessions() {
    let per_mode = SessionSubagents::new(policy(
        None,
        &[("research", "x/r"), ("code-reviewer", "x/y")],
        Parallel::default(),
    ));
    assert_eq!(
        per_mode
            .model_for(None, "research", None, s("x/main"))
            .unwrap(),
        s("x/r")
    );
    assert_eq!(
        per_mode
            .model_for(None, "agent", None, s("x/main"))
            .unwrap(),
        s("x/main")
    );
    assert_eq!(
        per_mode
            .model_for(None, "code-reviewer", s("x/persona"), s("x/main"))
            .unwrap(),
        s("x/y")
    );
    // What the model names for one call still wins, within the list.
    assert_eq!(
        per_mode
            .model_for(s("x/z"), "research", None, None)
            .unwrap(),
        s("x/z")
    );
}

/// A child that takes a moment and counts how many run at once. The moment is
/// on tokio's paused clock, so every child that may start has started before
/// the first one ends, on any machine.
#[derive(Default)]
struct Counting {
    now: AtomicU32,
    most: AtomicU32,
    done: AtomicU32,
    models: std::sync::Mutex<Vec<Option<String>>>,
}

#[async_trait]
impl ChildRunner for Counting {
    async fn run(&self, args: SpawnArgs) -> ToolOutput {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        self.models
            .lock()
            .unwrap()
            .push(args.model_override.clone());
        tokio::time::sleep(Duration::from_millis(60)).await;
        self.now.fetch_sub(1, Ordering::SeqCst);
        self.done.fetch_add(1, Ordering::SeqCst);
        ToolOutput::ok(&args.call_id, "finished")
    }
}

fn spawn_call(n: usize, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: format!("c{n}"),
        name: "task".into(),
        args,
    }
}

/// Starts `count` sub-agents at once under `policy`; returns the runner.
async fn start(count: usize, policy: SubagentPolicy) -> (Arc<Counting>, Vec<ToolOutput>) {
    let runner = Arc::new(Counting::default());
    let task = Arc::new(
        make_task()
            .with_runner(runner.clone())
            .with_subagents(Arc::new(SessionSubagents::new(policy))),
    );
    let calls = (0..count).map(|n| {
        let task = task.clone();
        async move {
            task.execute(&spawn_call(n, json!({"prompt": format!("independent part {n}: list the files of src/{n}"), "mode": "research"})))
                .await
        }
    });
    let outputs = futures::future::join_all(calls).await;
    (runner, outputs)
}

#[tokio::test(start_paused = true)]
async fn no_more_than_the_limit_run_at_once_and_all_finish() {
    let (runner, outputs) = start(5, policy(None, &[], Parallel::Limit(2))).await;
    assert!(outputs.iter().all(|o| !o.is_error), "{outputs:?}");
    assert_eq!(runner.done.load(Ordering::SeqCst), 5);
    assert_eq!(runner.most.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn eight_run_at_once_unless_the_person_says_otherwise() {
    let (runner, _) = start(10, SubagentPolicy::default()).await;
    assert_eq!(runner.most.load(Ordering::SeqCst), 8);
    let (runner, _) = start(12, policy(None, &[], Parallel::Unlimited)).await;
    assert_eq!(runner.most.load(Ordering::SeqCst), 12);
}

#[tokio::test]
async fn none_start_when_the_person_allowed_none() {
    let (runner, outputs) = start(1, policy(None, &[], Parallel::Limit(0))).await;
    assert!(
        outputs[0].is_error && outputs[0].content.contains("no sub-agents"),
        "{:?}",
        outputs[0]
    );
    assert_eq!(runner.done.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn every_sub_agent_runs_on_an_allowed_model() {
    let (runner, outputs) = start(2, policy(Some(&["mock/z"]), &[], Parallel::default())).await;
    assert!(outputs.iter().all(|o| !o.is_error), "{outputs:?}");
    assert!(runner
        .models
        .lock()
        .unwrap()
        .iter()
        .all(|m| m.as_deref() == Some("mock/z")));
}

#[tokio::test]
async fn the_tool_changes_only_what_it_names_and_resets_to_the_configuration() {
    let configured = policy(None, &[], Parallel::Limit(3));
    let subagents = Arc::new(SessionSubagents::new(configured.clone()));
    let tool = SetSubagentPolicyTool::new(subagents.clone());
    let set = |args| ToolCall {
        id: "p".into(),
        name: "set_subagent_policy".into(),
        args,
    };
    let out = tool.execute(&set(json!({"max_parallel": 2}))).await;
    assert!(
        !out.is_error && out.content.contains("at most 2"),
        "{}",
        out.content
    );
    tool.execute(&set(json!({"mode_models": {"research": "x/r"}})))
        .await;
    assert_eq!(
        subagents.policy().max_parallel,
        Parallel::Limit(2),
        "unchanged by the second call"
    );
    assert_eq!(
        subagents
            .policy()
            .mode_models
            .get("research")
            .map(String::as_str),
        Some("x/r")
    );
    let out = tool
        .execute(&set(
            json!({"max_parallel": "unlimited", "models": ["x/a"]}),
        ))
        .await;
    assert!(
        out.content.contains("only x/a") && out.content.contains("no limit"),
        "{}",
        out.content
    );
    assert!(
        tool.execute(&set(json!({"max_parallel": -1})))
            .await
            .is_error
    );
    tool.execute(&set(json!({"reset": true}))).await;
    assert_eq!(subagents.policy(), configured);
}
