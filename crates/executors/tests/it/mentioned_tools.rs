// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small for its clients. If your team needs expertise in deferred tool
// disclosure for agents then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec: a tool the person mentions is loaded as if they had loaded it: it
//! joins the session's loaded tools after the ones already there, once, in
//! the request that follows the mention, and stays when the session is
//! suspended and restored. The list a request carries is a prefix of the next.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use sven_executors::{CompositeExecutorBuilder, ThreadStore, TurnExecutor};
use sven_hsm::{dispatch::Hsm, submachine::ErasedMachine, Context, Event, PermissionPolicy};
use sven_kernel::ErasedRuntime;
use sven_machines::ReactiveAgentMachine;
use sven_tool_registry::{
    ApprovalPolicy, Disclosure, MentionedTools, Tool, ToolCall, ToolCapability, ToolOutput,
    ToolRegistry, DISCOVERY_TOOL,
};

struct Named(&'static str, bool);

#[async_trait]
impl Tool for Named {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "A tool."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn is_mcp(&self) -> bool {
        self.1
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        ToolOutput::ok(&call.id, "ran")
    }
}

/// Records every request it is sent.
struct Recorder(Arc<Mutex<Vec<sven_model::CompletionRequest>>>);

#[async_trait]
impl sven_model::ModelProvider for Recorder {
    fn name(&self) -> &str {
        "recorder"
    }
    fn model_name(&self) -> &str {
        "recorder"
    }
    async fn complete(
        &self,
        req: sven_model::CompletionRequest,
    ) -> anyhow::Result<
        std::pin::Pin<
            Box<dyn futures::Stream<Item = anyhow::Result<sven_model::ResponseEvent>> + Send>,
        >,
    > {
        self.0.lock().unwrap().push(req);
        let events: Vec<anyhow::Result<sven_model::ResponseEvent>> = vec![
            Ok(sven_model::ResponseEvent::TextDelta("ok".into())),
            Ok(sven_model::ResponseEvent::Done),
        ];
        Ok(Box::pin(futures::stream::iter(events)))
    }
}

fn names(request: &sven_model::CompletionRequest) -> Vec<String> {
    request.tools.iter().map(|t| t.name.clone()).collect()
}

/// A session whose context already holds `loaded` (a tool the model loaded).
async fn session(
    loaded: &[&str],
) -> (
    ErasedRuntime,
    MentionedTools,
    Arc<Mutex<Vec<sven_model::CompletionRequest>>>,
) {
    let mut registry = ToolRegistry::new();
    for name in [DISCOVERY_TOOL, "shell", "web_fetch", "task"] {
        registry.register(Named(name, false));
    }
    for name in [
        "connectors-iris_main__get_cv_spec",
        "connectors-iris_main__list_claims",
        "connectors-github_work__create_issue",
    ] {
        registry.register(Named(name, true));
    }
    registry.set_disclosure(Disclosure::Deferred);
    let mentioned = MentionedTools::default();
    registry.set_mentions(mentioned.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let turn = TurnExecutor::new(
        Arc::new(Recorder(Arc::clone(&seen))),
        None,
        Arc::new(registry),
        Arc::new(Mutex::new(ThreadStore::new())),
        Arc::new(Mutex::new(std::collections::HashMap::new())),
        Arc::new(tokio::sync::Mutex::new(None)),
    );
    let mut context = Context::new();
    context.activate_tools(&loaded.iter().map(|n| (*n).to_string()).collect::<Vec<_>>());
    let rt = ErasedRuntime::spawn(
        Box::new(Hsm::new(ReactiveAgentMachine::new())) as Box<dyn ErasedMachine>,
        context,
        PermissionPolicy::builder().build(),
        CompositeExecutorBuilder::default().with_turn(turn).build(),
        64,
    );
    (rt, mentioned, seen)
}

async fn ask(rt: &ErasedRuntime, seen: &Mutex<Vec<sven_model::CompletionRequest>>, text: &str) {
    let before = seen.lock().unwrap().len();
    rt.post(Event::user_message(text)).await;
    for _ in 0..300 {
        if seen.lock().unwrap().len() > before {
            // Let the turn finish so the next message starts a new one.
            tokio::time::sleep(Duration::from_millis(100)).await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the model was not asked");
}

#[tokio::test]
async fn a_mention_appends_to_the_loaded_tools_and_a_later_load_follows_it() {
    let (rt, mentioned, seen) = session(&["web_fetch"]).await;
    ask(&rt, &seen, "hello").await;
    let first = names(seen.lock().unwrap().last().unwrap());
    assert!(first.contains(&"web_fetch".to_string()));
    assert!(
        !first.iter().any(|n| n.starts_with("connectors-")),
        "{first:?}"
    );

    mentioned.add(["connectors-iris_main__"]);
    ask(&rt, &seen, "@iris what changed?").await;
    let second = names(seen.lock().unwrap().last().unwrap());
    assert_eq!(
        &second[..first.len()],
        first.as_slice(),
        "a prefix of the next"
    );
    assert_eq!(
        second[first.len()..],
        [
            "connectors-iris_main__get_cv_spec",
            "connectors-iris_main__list_claims"
        ],
        "after what was loaded before"
    );

    // The model loads `task` afterwards: it goes after the mentioned tools.
    rt.post(Event::ToolsActivated {
        names: vec!["task".into()],
    })
    .await;
    ask(&rt, &seen, "and now?").await;
    let third = names(seen.lock().unwrap().last().unwrap());
    assert_eq!(&third[..second.len()], second.as_slice());
    assert_eq!(third[second.len()..], ["task"]);

    // Mentioning again adds nothing.
    mentioned.add(["connectors-iris_main__"]);
    ask(&rt, &seen, "@iris again").await;
    assert_eq!(names(seen.lock().unwrap().last().unwrap()), third);
    rt.abort();
}

#[tokio::test]
async fn the_mentioned_tools_belong_to_the_state_a_snapshot_restores() {
    let (rt, mentioned, seen) = session(&[]).await;
    mentioned.add(["connectors-iris_main__"]);
    ask(&rt, &seen, "@iris what changed?").await;
    let snapshot = rt.capture().await.expect("a snapshot");
    rt.abort();
    assert_eq!(
        snapshot.context.active_tools,
        [
            "connectors-iris_main__get_cv_spec",
            "connectors-iris_main__list_claims"
        ]
    );
    let kept: Context =
        serde_json::from_value(serde_json::to_value(&snapshot.context).unwrap()).unwrap();
    assert_eq!(kept.active_tools, snapshot.context.active_tools);
}
