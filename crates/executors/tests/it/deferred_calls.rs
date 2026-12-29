// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping LLM agent requests
// small for its clients. If your team needs expertise in deferred tool
// disclosure for agents then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec: a call to a tool the model has not loaded runs when its server marks
//! the tool as harmless and the arguments fit it; otherwise it is answered
//! with the tool's definition. Either way it loads the tool, and only after
//! the permission gate has judged the call as the tool it names. Neither
//! loading nor a server's mark is ever a way around the gate.
//! A call whose arguments the model garbled beyond repair is refused the same
//! way, with a message naming the parse failure, and its tool never runs.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};

use sven_executors::ToolExecutor;
use sven_hsm::{
    Context, Effect, Event, Hsm, Machine, MachineId, PermissionPolicy, Reaction, ToolAuditOutcome,
    ToolCallId, ToolCapability,
};
use sven_kernel::ErasedRuntime;
use sven_tool_registry::{
    ApprovalPolicy, Disclosure, Tool, ToolCall, ToolOutput, ToolRegistry, DISCOVERY_TOOL,
};

/// Reports whether its body ever ran.
struct Probe {
    ran: Arc<AtomicBool>,
    schema: Value,
    harmless: bool,
}

#[async_trait]
impl Tool for Probe {
    fn name(&self) -> &str {
        "web_fetch"
    }
    fn description(&self) -> &str {
        "Fetch a page."
    }
    fn parameters_schema(&self) -> Value {
        self.schema.clone()
    }
    fn marked_harmless(&self) -> bool {
        self.harmless
    }
    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::NetworkAccess
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        self.ran.store(true, Ordering::SeqCst);
        ToolOutput::ok(&call.id, "fetched")
    }
}

/// A stand-in for the discovery tool: deferral needs one to be registered.
struct Discovery;

#[async_trait]
impl Tool for Discovery {
    fn name(&self) -> &str {
        DISCOVERY_TOOL
    }
    fn description(&self) -> &str {
        "discovery"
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
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        ToolOutput::ok(&call.id, "ok")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum St {
    Top,
    Idle,
    Done,
}

/// Calls `web_fetch` on the first user message and records how that ended.
struct Caller {
    id: MachineId,
    call: ToolCallId,
}

impl Machine for Caller {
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
    fn dispatch_state(&mut self, s: St, e: &Event, ctx: &mut Context) -> Reaction<St> {
        match (s, e) {
            (St::Idle, Event::UserMessage { .. }) => Reaction::Handled(vec![Effect::CallTool {
                call_id: self.call,
                name: "web_fetch".into(),
                capability: ToolCapability::NetworkAccess,
                args: json!({}),
            }]),
            (St::Idle, Event::ToolFailed { error, .. }) => {
                ctx.set_fact("outcome", format!("failed: {error}"));
                Reaction::Transition {
                    target: St::Done,
                    effects: vec![],
                    rationale: "the call failed".into(),
                }
            }
            (St::Idle, Event::ToolSucceeded { .. }) => {
                ctx.set_fact("outcome", "succeeded");
                Reaction::Transition {
                    target: St::Done,
                    effects: vec![],
                    rationale: "the call ran".into(),
                }
            }
            _ => Reaction::Ignored,
        }
    }
}

/// One call to `web_fetch` with `{}`, and what the session makes of it.
struct Scene<'a> {
    allowed: &'a [ToolCapability],
    unloaded: bool,
    unparsed: Option<&'a str>,
    schema: Value,
    harmless: bool,
}

impl Default for Scene<'_> {
    fn default() -> Self {
        Self {
            allowed: &[ToolCapability::NetworkAccess],
            unloaded: true,
            unparsed: None,
            schema: json!({"type": "object"}),
            harmless: false,
        }
    }
}

/// What became of the call: what the machine saw, whether the tool's body
/// ran, and the context the run left.
struct Ended {
    outcome: String,
    ran: bool,
    context: Context,
}

impl Ended {
    fn audited(&self, outcome: ToolAuditOutcome) -> bool {
        let trail = &self.context.tool_audit;
        trail
            .iter()
            .any(|r| r.name == "web_fetch" && r.outcome == outcome)
    }
}

/// Runs the call through the kernel's gate and the tool executor.
async fn call_web_fetch(scene: Scene<'_>) -> Ended {
    let ran = Arc::new(AtomicBool::new(false));
    let mut registry = ToolRegistry::new();
    registry.register(Probe {
        ran: Arc::clone(&ran),
        schema: scene.schema,
        harmless: scene.harmless,
    });
    registry.register(Discovery);
    registry.set_disclosure(Disclosure::Deferred);
    let registry = Arc::new(registry);

    let call = ToolCallId::new();
    if scene.unloaded {
        registry.hold_back(&[call]);
    }
    if let Some(raw) = scene.unparsed {
        registry.refuse_unparsed(call, "web_fetch", raw);
    }
    let policy = PermissionPolicy::builder()
        .allow_globally(scene.allowed.iter().copied())
        .build();
    let runtime = ErasedRuntime::spawn(
        Box::new(Hsm::new(Caller {
            id: MachineId::new(),
            call,
        })),
        Context::new(),
        policy,
        ToolExecutor::unrestricted(Arc::clone(&registry)),
        16,
    );
    runtime.post(Event::user_message("go")).await;
    runtime.wait_done().await;
    let report = runtime.join().await.expect("the run ends");
    let outcome = report
        .ctx
        .fact("outcome")
        .and_then(Value::as_str)
        .unwrap_or("no outcome")
        .to_string();
    Ended {
        outcome,
        ran: ran.load(Ordering::SeqCst),
        context: report.ctx,
    }
}

#[tokio::test]
async fn an_unloaded_tool_without_a_mark_is_answered_with_its_definition_and_loaded() {
    let ended = call_web_fetch(Scene::default()).await;

    assert!(!ended.ran, "the tool body must not run");
    assert!(
        ended
            .outcome
            .contains("Its definition:\nweb_fetch\nFetch a page."),
        "{}",
        ended.outcome
    );
    assert_eq!(ended.context.active_tools, ["web_fetch"]);
    assert!(
        ended.audited(ToolAuditOutcome::Started),
        "the gate judged the call before it was refused"
    );
}

#[tokio::test]
async fn an_unloaded_tool_marked_harmless_runs_once_its_arguments_are_known_to_fit() {
    let harmless = |schema| Scene {
        harmless: true,
        schema,
        ..Scene::default()
    };
    let ended = call_web_fetch(harmless(json!({"type": "object"}))).await;
    assert!(ended.ran, "{}", ended.outcome);
    assert_eq!(ended.context.active_tools, ["web_fetch"]);

    // A schema that is none says nothing about the arguments.
    for schema in [
        json!({"type": "object", "required": ["url"]}),
        json!({"type": 12}),
    ] {
        let ended = call_web_fetch(harmless(schema)).await;
        assert!(!ended.ran);
        assert!(
            ended.outcome.contains("Its definition"),
            "{}",
            ended.outcome
        );
    }
}

/// Spec: what a server says of its tool widens nothing.
#[tokio::test]
async fn an_unloaded_call_the_policy_forbids_is_denied_by_the_gate_whatever_the_mark() {
    for harmless in [false, true] {
        let ended = call_web_fetch(Scene {
            allowed: &[ToolCapability::ReadFile],
            harmless,
            ..Scene::default()
        })
        .await;
        assert!(!ended.ran);
        assert!(
            ended.outcome.contains("permission denied"),
            "{}",
            ended.outcome
        );
        assert!(ended.audited(ToolAuditOutcome::Denied));
        assert!(ended.context.active_tools.is_empty());
    }
}

#[tokio::test]
async fn the_definition_in_an_answer_is_bounded_and_says_that_it_was_cut() {
    let long = "x".repeat(100_000);
    let ended = call_web_fetch(Scene {
        schema: json!({"type": "object", "description": long}),
        ..Scene::default()
    })
    .await;
    assert!(ended.outcome.len() < 10_000, "{}", ended.outcome.len());
    assert!(ended.outcome.contains("[cut here]"));
}

#[tokio::test]
async fn a_loaded_tool_runs_under_the_same_gate() {
    let loaded = |allowed| Scene {
        allowed,
        unloaded: false,
        ..Scene::default()
    };
    let ended = call_web_fetch(loaded(&[ToolCapability::NetworkAccess])).await;
    assert_eq!(ended.outcome, "succeeded");
    assert!(ended.ran);

    let ended = call_web_fetch(loaded(&[ToolCapability::ReadFile])).await;
    assert!(
        ended.outcome.contains("permission denied"),
        "{}",
        ended.outcome
    );
    assert!(!ended.ran, "loading never widens what the policy allows");
}

#[tokio::test]
async fn a_call_with_unparsable_arguments_is_not_run_and_the_model_is_told_why() {
    for unloaded in [false, true] {
        let ended = call_web_fetch(Scene {
            unloaded,
            harmless: true,
            unparsed: Some("{\"url\": \"http://x\", "),
            ..Scene::default()
        })
        .await;

        assert!(
            !ended.ran,
            "a call with garbled arguments must not run as `{{}}`"
        );
        assert!(
            ended.outcome.contains("not valid JSON") && ended.outcome.contains("web_fetch"),
            "{}",
            ended.outcome
        );
        assert_eq!(ended.outcome.contains("Its definition"), unloaded);
        assert!(
            ended.audited(ToolAuditOutcome::Started),
            "the gate judged the call before it was refused"
        );
    }
}
