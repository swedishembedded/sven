// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Production [`ChildSpawner`] for harness children.
//!
//! [`HarnessChildSpawner`] services `Effect::InstantiateSubmachine` (emitted
//! by a harness's `delegate` and `parallel` steps). For each child it builds
//! a **fully isolated** child kernel: a fresh [`Context`], a fresh
//! [`TurnExecutor`] (hence a fresh append-only conversation store), running
//! the registered harness document the descriptor names. The children run
//! concurrently on their own tokio tasks; when one ends, its structured
//! result is posted back to the parent as
//! `Event::Internal(SubmachineCompleted { result })` so the parent can
//! aggregate it.
//!
//! # The child's contract
//!
//! A child runs under the contract the kernel hands down - what the parent
//! holds in the state that spawned it - narrowed by this spawner's own terms
//! for a child:
//!
//! - capabilities: read, write, git, shell and network, each only if the
//!   parent holds it. Under a parent's manual approval, every call of the
//!   child that is not read-only is asked about, as the parent's are.
//! - tool rounds: the child's own cap, lowered to the session's
//!   `agent.max_tool_rounds` when that is smaller.
//! - wall clock: `agent.child_run_timeout_secs`, never later than the
//!   parent's own deadline.
//!
//! The child is stopped when its parent is cancelled or shut down, or when
//! its deadline passes; its tool calls in flight are aborted with it.
//!
//! # Reaching a person
//!
//! When the parent session has question and approval channels (see
//! [`HarnessChildSpawner::with_gates`]), a child's questions go to the same
//! question channel, answered as the parent's are - by the person in an
//! interactive session, at once with the no-user answer otherwise. Its
//! approvals follow the parent's approval mode: under auto a decision that
//! needs approval is approved at once, under manual it - and each tool call
//! that is not read-only - goes to the parent's approval channel, and the
//! child waits for the answer within its deadline. Without gates, a child that
//! needs a person ends with `ok: false` and says so.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::child_records::{record_child, ChildRecords};
use crate::Config;
use sven_executors::{
    ApprovalRequest, CompositeExecutorBuilder, ThreadStore, ToolExecutor, TurnExecutor,
    UserExecutor, UserQuestion,
};
use sven_hsm::{
    event::InternalEvent, submachine::ErasedMachine, ChildRunContract, Context, Event, Hsm,
    MachineId, ToolCallId,
};
use sven_kernel::{ChildRun, ChildSpawner, ErasedRuntime, EventSink, SystemClock};
use sven_machines::MAX_TOOL_ROUNDS_FACT;
use sven_tool_registry::ToolRegistry;
use sven_vocab::ApprovalMode;

/// The parent session's human-gate channels, shared with its children.
#[derive(Clone)]
struct Gates {
    questions: mpsc::Sender<UserQuestion>,
    approvals: mpsc::Sender<ApprovalRequest>,
    /// Whether the children's approvals go to `approvals` or are given.
    approval_mode: ApprovalMode,
}

/// Spawns the isolated harness child kernels a session's `delegate` and
/// `parallel` steps name.
#[derive(Clone)]
pub struct HarnessChildSpawner {
    default_model: Arc<dyn sven_model::ModelProvider>,
    config: Arc<Config>,
    tool_registry: Arc<ToolRegistry>,
    gates: Option<Gates>,
    harnesses: Arc<sven_harness_runtime::HarnessRegistry>,
    /// The root a child's `Effect::Verify` is jailed to; without one a child
    /// has no verifier and a verify step of it fails.
    verify_root: Option<PathBuf>,
    /// Decoding every child request carries: the parent's, so a child's
    /// sampling identity is recorded in its trajectory.
    decoding: sven_turn::Decoding,
    /// Where finished children leave their records, when the parent's export
    /// wants them.
    records: Option<ChildRecords>,
}

impl HarnessChildSpawner {
    /// Create a spawner sharing the parent's model, config, and tool registry.
    #[must_use]
    pub fn new(
        default_model: Arc<dyn sven_model::ModelProvider>,
        config: Arc<Config>,
        tool_registry: Arc<ToolRegistry>,
    ) -> Self {
        Self {
            default_model,
            config,
            tool_registry,
            gates: None,
            harnesses: Arc::new(sven_harness_runtime::HarnessRegistry::new()),
            verify_root: None,
            decoding: sven_turn::Decoding::default(),
            records: None,
        }
    }

    /// Gives every child a verifier jailed to `root` - the root its parent
    /// session verifies against - so a verify step of a child can run.
    #[must_use]
    pub fn with_verify_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.verify_root = Some(root.into());
        self
    }

    /// Keeps a record of every child that finishes in `records`: its
    /// conversation, requests and tool actions, as trajectories.
    #[must_use]
    pub fn with_records(mut self, records: ChildRecords) -> Self {
        self.records = Some(records);
        self
    }

    /// Makes every child decode as `decoding` says.
    #[must_use]
    pub fn with_decoding(mut self, decoding: sven_turn::Decoding) -> Self {
        self.decoding = decoding;
        self
    }

    /// The named harness documents children may be: what a `delegate` or
    /// `parallel` descriptor's harness name resolves against.
    #[must_use]
    pub fn with_harnesses(mut self, harnesses: Arc<sven_harness_runtime::HarnessRegistry>) -> Self {
        self.harnesses = harnesses;
        self
    }

    /// Lets children ask the parent's person: their questions and, under
    /// the parent's `approval_mode`, approval requests go to these channels,
    /// the same ones the parent session's own gates use.
    #[must_use]
    pub fn with_gates(
        mut self,
        questions: mpsc::Sender<UserQuestion>,
        approvals: mpsc::Sender<ApprovalRequest>,
        approval_mode: ApprovalMode,
    ) -> Self {
        self.gates = Some(Gates {
            questions,
            approvals,
            approval_mode,
        });
        self
    }

    /// The child's executor: its own turn loop and tool slot, the parent's
    /// gates when there are any, all stopped with the child's run.
    /// The child's tool calls are held to their registered capability (see
    /// [`ToolExecutor::with_capability_reconciliation`]): a harness child
    /// derives a call's capability from the tool's name.
    fn executor(
        &self,
        contract: &ChildRunContract,
        run: &ChildRun,
    ) -> (
        sven_executors::CompositeExecutor,
        Arc<std::sync::Mutex<ThreadStore>>,
    ) {
        let conv_store = Arc::new(std::sync::Mutex::new(ThreadStore::new()));
        let record_store = Arc::clone(&conv_store);
        let call_id_to_thread = Arc::new(std::sync::Mutex::new(HashMap::<
            ToolCallId,
            (String, String),
        >::new()));
        // The turn executor's abort slot is per child; the run itself is
        // stopped through its cancel scope, which drops the turn in flight.
        let turn_abort_slot = Arc::new(tokio::sync::Mutex::new(None));

        let resolver_config = Arc::clone(&self.config);
        // `ModelResolver` is a synchronous `Fn` called inside a running turn,
        // so a per-state or per-child model is built unprobed.
        let model_resolver: sven_turn::ModelResolver = Arc::new(move |model_str: &str| {
            Ok(crate::model_provider::for_spec(&resolver_config, model_str)?.1)
        });

        let turn_executor = TurnExecutor::new(
            self.default_model.clone(),
            Some(model_resolver),
            Arc::clone(&self.tool_registry),
            Arc::clone(&conv_store),
            Arc::clone(&call_id_to_thread),
            turn_abort_slot,
        )
        .with_turn_limits(
            self.config
                .agent
                .turn_limits()
                .with_max_output_tokens(contract.max_output_tokens)
                .with_decoding(self.decoding),
        )
        // A child with a deadline of its own is told how long it has.
        .with_time_budget(
            contract
                .remaining(Instant::now())
                .map(sven_turn::TimeBudget::starting_now),
        );

        let tool_executor = ToolExecutor::with_shared_store(
            Arc::clone(&self.tool_registry),
            Default::default(),
            call_id_to_thread,
            conv_store,
        )
        .with_cancel(run.cancel.clone())
        .with_capability_reconciliation();

        let mut builder = CompositeExecutorBuilder::default()
            .with_turn(turn_executor)
            .with_tool_executor(tool_executor)
            .with_timers(Arc::new(SystemClock::new()));
        if let Some(root) = &self.verify_root {
            builder = builder.with_verify(root);
        }
        let executor = match &self.gates {
            Some(gates) => builder.with_user_slot(Box::new(
                UserExecutor::new(gates.questions.clone(), gates.approvals.clone())
                    .with_approval_mode(gates.approval_mode)
                    .with_preapproval(crate::mode_policy::preapproval(&self.config.tools, None)),
            )),
            None => builder,
        }
        .build();
        (executor, record_store)
    }
}

/// The depth a harness child runs at when its descriptor names none: a
/// child of a top-level run, which itself runs at depth 1.
const DEFAULT_CHILD_DEPTH: u64 = 2;

#[async_trait]
impl ChildSpawner for HarnessChildSpawner {
    async fn spawn_child(
        &self,
        machine: MachineId,
        descriptor: Value,
        run: ChildRun,
        parent: EventSink,
    ) {
        // What the descriptor names decides what the child is: a registered
        // harness document (a delegate step), or nothing anyone can
        // interpret - which reports, it never hangs.
        if let Some(name) = descriptor.get("harness").and_then(Value::as_str) {
            self.spawn_harness_child(machine, name, &descriptor, run, parent)
                .await;
        } else {
            self.report_failure(
                machine,
                json!({"ok": false, "error": "the child descriptor names no harness"}),
                parent,
            )
            .await;
        }
    }
}

impl HarnessChildSpawner {
    /// Reports a child's failure to start as its completion: a parent
    /// waiting on the child gets a result shaped like the other failure
    /// results, immediately, rather than a hang.
    async fn report_failure(&self, machine: MachineId, result: Value, parent: EventSink) {
        let _ = parent
            .emit(Event::Internal(InternalEvent::SubmachineCompleted {
                machine: machine.as_uuid().to_string(),
                result,
            }))
            .await;
    }

    /// A harness child runs a registered harness document as an isolated
    /// child kernel with the descriptor's input namespace. Its contract is the parent's
    /// inherited one narrowed by the child's own declared capabilities: a
    /// child holds only what both its parent and its own document allow.
    /// It may delegate in turn - its descriptor carries the
    /// depth it runs at, so the plan's `max_delegate_depth` bounds the whole
    /// chain. The plan's terminal outcome is the child's result.
    async fn spawn_harness_child(
        &self,
        machine: MachineId,
        name: &str,
        descriptor: &Value,
        run: ChildRun,
        parent: EventSink,
    ) {
        let input = descriptor.get("input").cloned().unwrap_or(json!({}));
        let depth = descriptor
            .get("depth")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_CHILD_DEPTH);
        let Some(plan) = self.harnesses.resolve(name) else {
            self.report_failure(
                machine,
                json!({"ok": false, "error": format!("unknown harness `{name}`")}),
                parent,
            )
            .await;
            return;
        };
        let data = sven_harness_runtime::HarnessRunData::from_parts((*plan).clone(), input)
            .with_delegate_depth(depth)
            .with_ceiling(sven_harness_runtime::Ceiling::from_value(
                descriptor.get("budget"),
            ));
        let own = ChildRunContract::new(
            sven_harness_runtime::HarnessMachine::permission_policy_for(&data),
        );
        let contract = run.contract.narrow(&own);
        let run = ChildRun {
            contract: contract.clone(),
            cancel: run.cancel,
        };
        let (executor, store) = self.executor(&contract, &run);
        let rt = ErasedRuntime::spawn_child_run(
            Box::new(Hsm::new(sven_harness_runtime::HarnessMachine::new(data)))
                as Box<dyn ErasedMachine>,
            child_context(&contract),
            executor,
            64,
            Some(Arc::new(self.clone()) as Arc<dyn ChildSpawner>),
            run,
        );
        // The child contract's start signal: a harness run begins on a
        // message, exactly as a top-level run's caller kicks it.
        let _ = rt.sink().emit(Event::user_message("start")).await;
        self.report_when_done(
            rt,
            machine,
            store,
            descriptor.clone(),
            parent,
            |ended| match ended {
                Ok(report) => sven_harness_runtime::child_result(
                    report.state_label == "Completed",
                    &report.ctx,
                ),
                Err(e) => json!({"ok": false, "error": format!("harness run failed: {e}")}),
            },
        );
    }

    /// Harvests a child on its own task, so the parent loop is never blocked
    /// and siblings run concurrently: once the child's run ends, keeps its
    /// record (started with `record`) when the parent's export wants one,
    /// and reports to the parent what `result` makes of how the run ended.
    fn report_when_done(
        &self,
        rt: ErasedRuntime,
        machine: MachineId,
        store: Arc<std::sync::Mutex<ThreadStore>>,
        record: Value,
        parent: EventSink,
        result: impl FnOnce(Result<sven_hsm::ErasedReport, tokio::task::JoinError>) -> Value
            + Send
            + 'static,
    ) {
        let machine_id = machine.as_uuid().to_string();
        let records = self.records.clone();
        let model = self.default_model.model_name().to_string();
        tokio::spawn(async move {
            rt.wait_done().await;
            let result = result(rt.join().await);
            if let Some(records) = records {
                records.push(record_child(&store, &machine_id, &record, &model));
            }
            let _ = parent
                .emit(Event::Internal(InternalEvent::SubmachineCompleted {
                    machine: machine_id,
                    result,
                }))
                .await;
        });
    }
}

/// A child's own context: its contract's tool-round cap, when it has one.
fn child_context(contract: &ChildRunContract) -> Context {
    let mut ctx = Context::new();
    if let Some(rounds) = contract.max_tool_rounds {
        ctx.set_fact(MAX_TOOL_ROUNDS_FACT, rounds);
    }
    ctx
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sven_hsm::PermissionPolicy;
    use sven_hsm::{Machine, Reaction};
    use sven_machines::machines::reactive_agent::ReactiveState;
    use sven_machines::ReactiveAgentMachine;
    use sven_model::ResponseEvent;
    use sven_model_mock::ScriptedMockProvider;

    use super::*;

    fn spawner(model: ScriptedMockProvider, config: Config) -> HarnessChildSpawner {
        HarnessChildSpawner::new(
            Arc::new(model),
            Arc::new(config),
            Arc::new(ToolRegistry::new()),
        )
    }

    /// The parent a test child inherits from: the ordinary agent's policy.
    fn parent_contract() -> ChildRunContract {
        ChildRunContract::inherit(
            &ReactiveAgentMachine::permission_policy(),
            &ReactiveState::Idle,
        )
    }

    /// Records the one child result it is sent.
    struct Collector(MachineId);

    impl Machine for Collector {
        type State = bool;
        fn id(&self) -> MachineId {
            self.0
        }
        fn top(&self) -> bool {
            false
        }
        fn initial(&self) -> bool {
            false
        }
        fn superstate(&self, _s: bool) -> bool {
            false
        }
        fn is_terminal(&self, s: bool) -> bool {
            s
        }
        fn all_states(&self) -> Vec<bool> {
            vec![false, true]
        }
        fn dispatch_state(&mut self, _s: bool, event: &Event, ctx: &mut Context) -> Reaction<bool> {
            match event {
                Event::Internal(InternalEvent::SubmachineCompleted { result, .. }) => {
                    ctx.set_fact("child", result.clone());
                    Reaction::transition(true, [], "child reported")
                }
                _ => Reaction::Ignored,
            }
        }
    }

    /// A parent whose machine keeps the one child result it is sent.
    fn collecting_parent() -> ErasedRuntime {
        ErasedRuntime::spawn(
            Box::new(Hsm::new(Collector(MachineId::new()))) as Box<dyn ErasedMachine>,
            Context::new(),
            PermissionPolicy::builder().build(),
            sven_executors::CompositeExecutorBuilder::default().build(),
            8,
        )
    }

    /// The result the child of `parent` reported, once the parent ended.
    async fn reported(parent: ErasedRuntime) -> Value {
        tokio::time::timeout(Duration::from_secs(15), parent.wait_done())
            .await
            .expect("the child reports to its parent");
        let report = parent.join().await.unwrap();
        report.ctx.fact("child").cloned().unwrap()
    }

    /// The one-task workflow the harness children of these tests run: a
    /// single model turn whose answer the workflow returns.
    const THINKER: &str = r#"
api_version: "2"
name: thinker
execution: { limits: { model_turns: 2 } }
workflow:
  - name: think
    model_only: true
    task: Think.
outputs:
  thought: { type: string, value: "{{ tasks.think.output }}" }
"#;

    /// A registry holding the workflow above.
    fn harness_registry() -> Arc<sven_harness_runtime::HarnessRegistry> {
        let registry = sven_harness_runtime::HarnessRegistry::new();
        registry.register(THINKER).expect("the document registers");
        Arc::new(registry)
    }

    fn child_run(parent: &ErasedRuntime) -> ChildRun {
        ChildRun {
            contract: parent_contract(),
            cancel: parent.cancel_scope().child(),
        }
    }

    /// A harness child resolves its plan through the registry and reports
    /// the plan's terminal outcome as its result, in the envelope a parent
    /// reads. It advances past its model turn by itself: no tick driver
    /// pumps a spawned run, so the run walks on after storing a turn's
    /// answer, or the child never reports to its parent.
    #[tokio::test]
    async fn a_harness_child_runs_the_registered_plan_and_reports_its_outcome() {
        let records = ChildRecords::default();
        let spawner = spawner(
            ScriptedMockProvider::new(vec![vec![
                ResponseEvent::TextDelta("deep".into()),
                ResponseEvent::Done,
            ]]),
            Config::default(),
        )
        .with_harnesses(harness_registry())
        .with_records(records.clone());
        let parent = collecting_parent();
        spawner
            .spawn_child(
                MachineId::new(),
                json!({"harness": "thinker", "input": {}}),
                child_run(&parent),
                parent.sink(),
            )
            .await;
        let result = reported(parent).await;
        assert_eq!(result["ok"], json!(true), "{result}");
        assert_eq!(result["value"], json!({"thought": "deep"}), "{result}");
        let kept = records.finished();
        assert_eq!(kept.len(), 1, "the finished child is recorded");
        assert_eq!(
            kept[0].descriptor,
            json!({"harness": "thinker", "input": {}})
        );
    }

    /// What a harness-capable spawner's child started with `descriptor`
    /// reports.
    async fn harness_child_result(descriptor: Value) -> Value {
        let spawner = spawner(ScriptedMockProvider::new(vec![]), Config::default())
            .with_harnesses(harness_registry());
        let parent = collecting_parent();
        spawner
            .spawn_child(
                MachineId::new(),
                descriptor,
                child_run(&parent),
                parent.sink(),
            )
            .await;
        reported(parent).await
    }

    /// A harness child that asks which tool to build with, then builds with
    /// a shell call: the two things a child can need a person for.
    const BUILDER: &str = r#"
api_version: "2"
name: builder
capabilities: [ReadFile, ExecuteShell]
agent: { tools: [ask_question, shell] }
execution: { limits: { model_turns: 4, tool_calls: 3 } }
workflow:
  - name: build
    task: Pick a build tool, then build.
outputs:
  built: { type: string, value: "{{ tasks.build.output }}" }
"#;

    /// A shell tool that needs approval and records how often it ran.
    struct Shell(Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait::async_trait]
    impl sven_tool_api::Tool for Shell {
        fn name(&self) -> &str {
            "shell"
        }
        fn description(&self) -> &str {
            "runs a command"
        }
        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn default_policy(&self) -> sven_tool_api::ApprovalPolicy {
            sven_tool_api::ApprovalPolicy::Ask
        }
        fn kernel_capability(&self) -> sven_hsm::ToolCapability {
            sven_hsm::ToolCapability::ExecuteShell
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            sven_tool_api::ToolOutput::ok(&call.id, "built")
        }
    }

    fn tool_call(id: &str, name: &str, args: Value) -> Vec<ResponseEvent> {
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

    /// The model asks which build tool to use, runs the shell, and reports.
    fn builder_model() -> ScriptedMockProvider {
        ScriptedMockProvider::new(vec![
            tool_call(
                "q1",
                "ask_question",
                json!({"questions": [{"prompt": "Which build tool?", "options": ["make", "cargo"]}]}),
            ),
            tool_call("s1", "shell", json!({"command": "make"})),
            vec![
                ResponseEvent::TextDelta("built".into()),
                ResponseEvent::Done,
            ],
        ])
    }

    /// A harness child's session as the parent's person sees it.
    struct ChildSession {
        /// Prompts of the questions the child put to the person.
        questions: Vec<String>,
        /// Tools of the approvals the child put to the person.
        approvals: Vec<String>,
        /// How often the shell ran.
        shell_runs: usize,
        /// What the child's model was last sent.
        told: String,
        result: Value,
    }

    /// Runs the `builder` harness as a child of a parent under `approval`,
    /// the person answering a question `answer` and every approval
    /// `approve`.
    async fn child_session(approval: ApprovalMode, answer: &str, approve: bool) -> ChildSession {
        let model = builder_model();
        let last_request = Arc::clone(&model.last_request);
        let shell_runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (question_tx, mut question_rx) = mpsc::channel::<sven_tools_agent::QuestionRequest>(4);
        let mut tools = ToolRegistry::new();
        tools.register(sven_tools_agent::AskQuestionTool::new_tui(question_tx));
        tools.register(Shell(Arc::clone(&shell_runs)));
        let (gate_questions, _gate_questions_rx) = mpsc::channel(4);
        let (approvals, mut approval_rx) = mpsc::channel::<ApprovalRequest>(4);
        let registry = sven_harness_runtime::HarnessRegistry::new();
        registry.register(BUILDER).expect("the document registers");
        let spawner = HarnessChildSpawner::new(
            Arc::new(model),
            Arc::new(Config::default()),
            Arc::new(tools),
        )
        .with_harnesses(Arc::new(registry))
        .with_gates(gate_questions, approvals, approval);

        let parent = collecting_parent();
        let run = ChildRun {
            contract: ChildRunContract::inherit(
                &crate::mode_policy::with_approval(
                    ReactiveAgentMachine::permission_policy(),
                    approval,
                ),
                &ReactiveState::Idle,
            ),
            cancel: parent.cancel_scope().child(),
        };
        spawner
            .spawn_child(
                MachineId::new(),
                json!({"harness": "builder", "input": {}}),
                run,
                parent.sink(),
            )
            .await;

        let person_answers = answer.to_string();
        let person = tokio::spawn(async move {
            let (mut questions, mut approvals) = (Vec::new(), Vec::new());
            loop {
                tokio::select! {
                    Some(question) = question_rx.recv() => {
                        questions.push(question.questions[0].prompt.clone());
                        let _ = question.answer_tx.send(person_answers.clone());
                    }
                    Some(request) = approval_rx.recv() => {
                        approvals.push(request.call.as_ref().map(|c| c.name.clone()).unwrap_or_default());
                        let _ = request.reply_tx.send(approve);
                    }
                    else => break,
                }
            }
            (questions, approvals)
        });
        let result = reported(parent).await;
        drop(spawner);
        let (questions, approvals) = tokio::time::timeout(Duration::from_secs(15), person)
            .await
            .expect("the gates close with the child")
            .unwrap();
        let told = format!("{:?}", last_request.lock().unwrap());
        ChildSession {
            questions,
            approvals,
            shell_runs: shell_runs.load(std::sync::atomic::Ordering::SeqCst),
            told,
            result,
        }
    }

    #[tokio::test]
    async fn a_harness_childs_question_reaches_the_parents_person_and_the_answer_comes_back() {
        let session = child_session(ApprovalMode::Auto, "cargo", true).await;
        assert_eq!(session.questions.len(), 1);
        assert!(session.questions[0].contains("Which build tool?"));
        assert!(session.told.contains("cargo"), "{}", session.told);
        assert_eq!(session.result["ok"], json!(true), "{}", session.result);
    }

    #[tokio::test]
    async fn a_harness_child_of_an_auto_parent_runs_its_shell_call_without_asking() {
        let session = child_session(ApprovalMode::Auto, "cargo", false).await;
        assert_eq!((session.shell_runs, session.approvals.len()), (1, 0));
    }

    #[tokio::test]
    async fn a_harness_child_of_a_manual_parent_runs_a_call_the_person_approves() {
        let session = child_session(ApprovalMode::Manual, "cargo", true).await;
        assert_eq!(session.approvals, ["shell"]);
        assert_eq!(session.shell_runs, 1);
        assert_eq!(session.result["ok"], json!(true), "{}", session.result);
    }

    #[tokio::test]
    async fn a_harness_child_of_a_manual_parent_does_not_run_a_call_the_person_denies() {
        let session = child_session(ApprovalMode::Manual, "cargo", false).await;
        assert_eq!(session.approvals, ["shell"]);
        assert_eq!(session.shell_runs, 0, "the denied call never ran");
    }

    /// A child nobody can resolve reports, never hangs: an unknown harness
    /// name completes at once with an error result.
    #[tokio::test]
    async fn an_unknown_harness_name_completes_with_an_error_result() {
        let result = harness_child_result(json!({"harness": "ghost", "input": {}})).await;
        assert_eq!(result["ok"], json!(false), "{result}");
        assert!(result["error"].as_str().unwrap().contains("ghost"));
    }

    /// A descriptor nobody can interpret reports, never hangs.
    #[tokio::test]
    async fn an_uninterpretable_descriptor_completes_with_an_error_result() {
        let result = harness_child_result(json!({})).await;
        assert_eq!(result["ok"], json!(false), "{result}");
    }
}
