// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small and their tool lists stable for its clients. If your team needs
// expertise in deferred tool disclosure for agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec: the tools the calls of one reply load are offered in the order of the
//! calls, not the order the calls finished. A call that is refused loads
//! nothing, and a call that finishes late never holds back the result of one
//! that finished early.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{oneshot, watch};

use sven_executors::ToolExecutor;
use sven_hsm::{
    Context, Effect, Event, Hsm, Machine, MachineId, PermissionPolicy, Reaction, ToolCallId,
    ToolCapability,
};
use sven_kernel::ErasedRuntime;
use sven_tool_registry::{ApprovalPolicy, Tool, ToolCall, ToolOutput, ToolRegistry};

/// A tool that runs until the test releases it, and then asks for `loads`.
struct Loader {
    name: &'static str,
    loads: &'static str,
    release: Mutex<Option<oneshot::Receiver<()>>>,
}

impl Loader {
    fn new(name: &'static str, loads: &'static str) -> (Self, oneshot::Sender<()>) {
        let (tx, rx) = oneshot::channel();
        let tool = Self {
            name,
            loads,
            release: Mutex::new(Some(rx)),
        };
        (tool, tx)
    }
}

#[async_trait]
impl Tool for Loader {
    fn name(&self) -> &str {
        self.name
    }
    fn description(&self) -> &str {
        "loads another tool"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object"})
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }
    fn activated_tools(&self, _args: &Value) -> Vec<String> {
        vec![self.loads.to_string()]
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let release = self.release.lock().unwrap().take();
        if let Some(release) = release {
            let _ = release.await;
        }
        ToolOutput::ok(&call.id, "loaded")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum St {
    Top,
    Idle,
    Done,
}

type Call = (ToolCallId, &'static str, ToolCapability);

/// Makes `calls` in one reply and publishes the calls that succeeded, ending
/// once every call has answered.
struct Reply {
    id: MachineId,
    calls: Vec<Call>,
    answered: usize,
    succeeded: watch::Sender<Vec<ToolCallId>>,
}

impl Machine for Reply {
    type State = St;
    fn id(&self) -> MachineId {
        self.id
    }
    fn top(&self) -> St {
        St::Top
    }
    fn initial(&self) -> St {
        St::Idle
    }
    fn superstate(&self, _: St) -> St {
        St::Top
    }
    fn is_terminal(&self, s: St) -> bool {
        s == St::Done
    }
    fn dispatch_state(&mut self, s: St, e: &Event, _: &mut Context) -> Reaction<St> {
        let answered_call = match e {
            Event::ToolSucceeded { call_id, .. } => {
                self.succeeded.send_modify(|done| done.push(*call_id));
                true
            }
            Event::ToolFailed { .. } => true,
            _ => false,
        };
        match (s, e) {
            (St::Idle, Event::UserMessage { .. }) => Reaction::Handled(
                self.calls
                    .iter()
                    .map(|(call_id, name, capability)| Effect::CallTool {
                        call_id: *call_id,
                        name: (*name).into(),
                        capability: *capability,
                        args: json!({}),
                    })
                    .collect(),
            ),
            (St::Idle, _) if answered_call => {
                self.answered += 1;
                if self.answered < self.calls.len() {
                    return Reaction::Handled(vec![]);
                }
                Reaction::Transition {
                    target: St::Done,
                    effects: vec![],
                    rationale: "every call of the reply answered".into(),
                }
            }
            _ => Reaction::Ignored,
        }
    }
}

/// One call of a reply: the tool it names, the tool that call loads, and the
/// capability it is made as.
type Spec = (&'static str, &'static str, ToolCapability);

/// Runs a reply of `Loader` calls, releasing the calls in `release_order`
/// (indices into `calls`), each only once the one released before it has
/// delivered its result. Returns the context the run left.
async fn run_reply(calls: &[Spec], release_order: &[usize]) -> Context {
    let mut registry = ToolRegistry::new();
    let mut releases = Vec::new();
    let mut ids = Vec::new();
    for (name, loads, _) in calls {
        let (tool, release) = Loader::new(name, loads);
        registry.register(tool);
        releases.push(Some(release));
        ids.push(ToolCallId::new());
    }
    let (succeeded, mut watching) = watch::channel(Vec::new());
    let reply = Reply {
        id: MachineId::new(),
        calls: calls
            .iter()
            .zip(&ids)
            .map(|((name, _, capability), id)| (*id, *name, *capability))
            .collect(),
        answered: 0,
        succeeded,
    };
    let policy = PermissionPolicy::builder()
        .allow_globally([ToolCapability::ReadFile])
        .build();
    let runtime = ErasedRuntime::spawn(
        Box::new(Hsm::new(reply)),
        Context::new(),
        policy,
        ToolExecutor::unrestricted(Arc::new(registry)),
        16,
    );
    runtime.post(Event::user_message("go")).await;

    for index in release_order {
        let _ = releases[*index].take().unwrap().send(());
        let id = ids[*index];
        watching
            .wait_for(|done| done.contains(&id))
            .await
            .expect("the machine outlives the reply");
    }
    runtime.wait_done().await;
    runtime.join().await.expect("the run ends").ctx
}

#[tokio::test]
async fn tools_the_calls_of_a_reply_load_follow_the_order_of_the_calls() {
    // The second call finishes, its result delivered, before the first is
    // released: its result is not held back, its tool is still offered second.
    let ctx = run_reply(
        &[
            ("load_a", "tool_a", ToolCapability::ReadFile),
            ("load_b", "tool_b", ToolCapability::ReadFile),
        ],
        &[1, 0],
    )
    .await;
    assert_eq!(ctx.active_tools, ["tool_a", "tool_b"]);
}

#[tokio::test]
async fn a_refused_call_loads_nothing_beside_calls_that_finish_late() {
    // The middle call is refused by the gate (ExecuteShell is not allowed): it
    // never runs and is never released.
    let ctx = run_reply(
        &[
            ("load_a", "tool_a", ToolCapability::ReadFile),
            ("load_refused", "tool_refused", ToolCapability::ExecuteShell),
            ("load_c", "tool_c", ToolCapability::ReadFile),
        ],
        &[2, 0],
    )
    .await;
    assert_eq!(ctx.active_tools, ["tool_a", "tool_c"]);
}
