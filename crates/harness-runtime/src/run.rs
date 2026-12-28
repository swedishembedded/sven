// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The harness run's durable data plane.
//!
//! Everything a run knows lives in one JSON fact under
//! [`RUN_STATE_FACT`]: the current step id, every step's stored result,
//! the harness's own facts, the run inputs, and the small bookkeeping
//! records (what I/O is in flight, the active retry frame, the agent
//! loop's pending calls, the limit counters). Keeping it all in the
//! [`Context`](sven_hsm::Context) is what makes a run snapshot- and
//! restore-able like any other kernel machine — the machine struct itself
//! holds no run state.
//!
//! Each part of the state with rules of its own is a child module: the agent
//! loop, the calls held for approval, the budgets, the values the host
//! provides and the progress of each loop. The machine's handlers drive
//! them; nothing here depends on the machine.
//!
//! Path resolution follows the harness language's grammar: `steps.<id>.value`
//! is a step's stored result, `steps.<id>.<more>` indexes into it,
//! `facts.<name>` and `inputs.<name>` read the run's own namespaces.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_harness_spec::{Expr, HarnessBundle, HarnessPlan, Path, Template};
use sven_hsm::{Context, MachineId, ToolCallId};
use uuid::Uuid;

use crate::error::HarnessRunError;

pub(crate) mod agent_loop;
pub(crate) mod approval;
pub(crate) mod budget;
pub(crate) mod conversation;
pub(crate) mod goal;
pub(crate) mod host_values;
pub(crate) mod iteration;

use agent_loop::AgentLoop;
use approval::HeldGate;
use budget::Ceiling;
pub use conversation::{BlockedStep, ConversationTurn};
use host_values::RunValues;
use iteration::IterationState;

/// The context fact under which a harness run's whole state is serialized.
pub const RUN_STATE_FACT: &str = "harness.run";

/// The context fact under which a run's terminal outcome is reported: a
/// `return`'s resolved value, a `fail`'s code and message, or the cancelled
/// marker. The machine writes what it also keeps for its own `outcome()`
/// access into the context at the same dispatch, so a parent harvesting a
/// child's report — a caller that only ever holds the context — reads the
/// same value.
pub const OUTCOME_FACT: &str = "harness.outcome";

/// Derives the machine id of a child run a parent spawns.
///
/// Deterministic per (parent plan, step, branch, emission ordinal): a
/// restore or an event replay re-derives the same id, so a recorded child
/// completion still correlates after reconstruction, and repeated
/// delegation of one step still names its children apart. The ordinal is
/// the parent's `counts.children` counter at the emission — a pure function
/// of the run state a replay reconstructs.
#[must_use]
pub fn child_machine_id(plan: &str, step: &str, branch: Option<&str>, ordinal: u64) -> MachineId {
    let name = format!(
        "harness/child/{plan}/{step}/{}/{ordinal}",
        branch.unwrap_or("-")
    );
    MachineId::from_uuid(Uuid::new_v5(&Uuid::NAMESPACE_URL, name.as_bytes()))
}

/// Derives the tool call id of a harness step's call.
///
/// Deterministic per (harness, label): event-sourced replay and checkpoint
/// restore reproduce the same id, so a recorded `ToolSucceeded` still
/// correlates after a resume. A step's label is its step id.
#[must_use]
pub fn step_call_id(harness: &str, label: &str) -> ToolCallId {
    let name = format!("harness/{harness}/{label}");
    ToolCallId::from_uuid(Uuid::new_v5(&Uuid::NAMESPACE_URL, name.as_bytes()))
}

/// A compiled harness plan plus the inputs the run was started with.
///
/// Inputs beyond the plan's declared set are kept (a harness may read
/// undeclared inputs opportunistically); declared-but-missing inputs resolve
/// to nothing, which templates render visibly rather than inventing values
/// for.
#[derive(Debug, Clone)]
pub struct HarnessRunData {
    plan: HarnessPlan,
    inputs: Value,
    /// The bundle's digest, when the run was built from one: a checkpoint
    /// pins it, and a resume that offers a different bundle is refused —
    /// a changed import is a changed program.
    bundle_digest: Option<String>,
    /// Where this run sits in a delegation chain (a top-level run is 1).
    delegate_depth: u64,
    /// What the parent had left when it started this run.
    ceiling: Ceiling,
    /// What the host provides the run: its scratchpad, its trajectory file.
    pub(crate) host: RunValues,
}

impl HarnessRunData {
    /// Parses, validates and compiles `yaml`, storing `inputs` as the run's
    /// input namespace.
    ///
    /// # Errors
    ///
    /// Every parse, validation and compile failure of the harness language —
    /// a harness must fail offline, before anything runs.
    pub fn new(yaml: &str, inputs: Value) -> Result<Self, HarnessRunError> {
        Ok(Self {
            plan: sven_harness_spec::compile_str(yaml)?,
            inputs,
            bundle_digest: None,
            delegate_depth: 1,
            ceiling: Ceiling::default(),
            host: RunValues::default(),
        })
    }

    /// The compiled plan this run executes.
    #[must_use]
    pub fn plan(&self) -> &HarnessPlan {
        &self.plan
    }

    /// The run's input namespace.
    #[must_use]
    pub fn inputs(&self) -> &Value {
        &self.inputs
    }

    /// Builds a run from a compiled plan and the run's inputs — how a
    /// child spawner starts a registered harness without re-parsing it.
    #[must_use]
    pub fn from_parts(plan: HarnessPlan, inputs: Value) -> Self {
        Self {
            plan,
            inputs,
            bundle_digest: None,
            delegate_depth: 1,
            ceiling: Ceiling::default(),
            host: RunValues::default(),
        }
    }

    /// Builds a run from a bundle: the package's main document compiled with
    /// its imports, pinned to the bundle's digest.
    ///
    /// # Errors
    ///
    /// Every parse, validation and compile failure of the harness language,
    /// plus the package's own import checks.
    pub fn from_bundle(bundle: &HarnessBundle, inputs: Value) -> Result<Self, HarnessRunError> {
        let compiled = bundle.compile()?;
        Ok(Self {
            plan: compiled.plan,
            inputs,
            bundle_digest: Some(compiled.digest),
            delegate_depth: 1,
            ceiling: Ceiling::default(),
            host: RunValues::default(),
        })
    }

    /// Starts the run at `depth` of its delegation chain: how a child
    /// spawner tells a delegated child how many ancestors it has, so the
    /// plan's `max_delegate_depth` bounds the whole chain.
    #[must_use]
    pub fn with_delegate_depth(mut self, depth: u64) -> Self {
        self.delegate_depth = depth;
        self
    }

    /// Starts the run under a ceiling on its budgets: how a child spawner
    /// hands a delegated child what its parent still had, so a run's limits
    /// hold across the whole tree it starts.
    #[must_use]
    pub fn with_ceiling(mut self, ceiling: Ceiling) -> Self {
        self.ceiling = ceiling;
        self
    }

    /// What the parent had left when it started this run.
    #[must_use]
    pub fn ceiling(&self) -> Ceiling {
        self.ceiling
    }

    /// This run's depth in its delegation chain (a top-level run is 1).
    #[must_use]
    pub fn delegate_depth(&self) -> u64 {
        self.delegate_depth
    }

    /// The bundle this run was built from, as its digest; `None` for a run
    /// built from a bare document.
    #[must_use]
    pub fn bundle_digest(&self) -> Option<&str> {
        self.bundle_digest.as_deref()
    }

    /// Pins the run to a bundle digest — how a bundle resume attaches the
    /// pin its checkpoint carries.
    #[must_use]
    pub fn pinned_to_bundle(mut self, digest: String) -> Self {
        self.bundle_digest = Some(digest);
        self
    }
}

/// One executed step's stored result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    /// The value the step stored. Every side-effecting step stores under
    /// `value`; templates address it as `steps.<id>.value`.
    pub value: Value,
}

/// What a waiting state is waiting on. Derived when the side effect is
/// emitted; guards the completion events (a late or duplicate result for a
/// call nobody is waiting on is ignored) and the tick rule (a run with I/O
/// in flight does not advance its pure chain).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Waiting {
    /// A model turn (`predict` or `agent`).
    Model,
    /// One tool call's result.
    Tool,
    /// A verifier verdict.
    Verifier,
    /// A delegated child run.
    Child,
    /// A person's verdict at a person gate (nothing is in flight).
    Person,
}

/// The delegated child run currently in flight: the machine id the
/// `InstantiateSubmachine` effect carried (the correlation key for its
/// `SubmachineCompleted`) and the delegate step it belongs to. One child at
/// a time — the walk is linear.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildRun {
    /// The child's machine instance id, as the effect emitted it.
    pub machine: String,
    /// The delegate step that started it.
    pub step: String,
}

/// The side effect currently in flight, matched against completion events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inflight {
    /// The step that emitted it.
    pub step: String,
    /// The call id of the emitted `CallTool`, when the effect was one.
    pub call_id: Option<ToolCallId>,
}

/// Declared-limit counters, incremented as the run spends them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    /// Steps processed (every primitive execution).
    pub steps: u64,
    /// Model turns emitted.
    pub model_turns: u64,
    /// Tool calls emitted.
    pub tool_calls: u64,
    /// Child runs spawned.
    #[serde(default)]
    pub children: u64,
}

/// One structured record of what a run did: the execution trace a
/// checkpoint carries and an inspector reads. Records belong to the run
/// that wrote them — its own run state — and name cross-run operations
/// (child machine ids, tool call ids) explicitly, so nested children stay
/// associated with the parent step that started them, and failures point at
/// the step and operation they came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TraceRecord {
    /// A step began executing.
    StepStarted {
        /// The step that began.
        step: String,
        /// The step's primitive, in words (`predict`, `gate`, ...).
        primitive: String,
    },
    /// A step's result was stored; the id of the tool call that produced
    /// it, when the step called a tool.
    StepCompleted {
        /// The step that completed.
        step: String,
        /// The operation's call id, when the step called a tool.
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<ToolCallId>,
    },
    /// A `branch` step chose its successor.
    BranchSelected {
        /// The branch step.
        step: String,
        /// The condition's result.
        condition: bool,
        /// The step it selected.
        selected: String,
    },
    /// A `verify` step settled its verdict.
    Verified {
        /// The verifier's kind, in words (`file_exists`, ...).
        verifier: String,
        /// Whether the verdict passed.
        ok: bool,
    },
    /// An `iterate` step froze its collection.
    IterationStarted {
        /// The iterate step.
        step: String,
        /// How many items the collection holds.
        total: u64,
    },
    /// An `iterate` step started the body for an item (or a pass of an
    /// `until`, named by its number).
    ItemStarted {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
        /// How many times this item's body has been started, from 1.
        attempt: u64,
    },
    /// A finished task handed its files to the host.
    Published {
        /// The publish step.
        step: String,
        /// The task whose files these are.
        task: String,
        /// Each file's path and digest.
        files: Vec<sven_vocab::PublishedFile>,
    },
    /// An item's body finished with every check passed.
    ItemCompleted {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
    },
    /// An agent asked to set a run variable: whether it was stored, and why
    /// not when it was refused.
    VariableSet {
        /// The agent step.
        step: String,
        /// The variable.
        name: String,
        /// Whether the value was stored.
        stored: bool,
        /// The answer the agent was given.
        answer: String,
        /// The start of the value it sent (at most 400 characters).
        preview: String,
    },
    /// An item's body failed for good in a loop with `on_item_failure`; it was
    /// rolled back and the loop went on.
    ItemFailed {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
        /// Why it failed.
        reason: String,
    },
    /// A resumed `for_each` with `reconcile: refresh` read its collection
    /// again and merged it by item id.
    ItemsReconciled {
        /// The iterate step.
        step: String,
        /// Items that stayed as they were.
        kept: u64,
        /// Completed items whose content changed and are pending again.
        invalidated: u64,
        /// Items the refreshed collection added.
        added: u64,
        /// Items the refreshed collection no longer holds.
        removed: u64,
    },
    /// A resumed loop found that the files some completed items cover had
    /// changed, and made those items pending again.
    ItemsInvalidated {
        /// The iterate step.
        step: String,
        /// The ids of the items.
        items: Vec<String>,
    },
    /// A model turn was asked again (attempt 1 is the first retry).
    TurnRetried {
        /// The step whose turn it was.
        step: String,
        /// Why: `empty_reply`, `transient`, or what a repair turn answers
        /// (`invalid_answer`, `output_truncated`).
        reason: String,
        /// Which retry this is.
        attempt: u64,
    },
    /// A `gate` step judged its command's report.
    GateEvaluated {
        /// The gate step.
        step: String,
        /// Whether the gate passed.
        passed: bool,
        /// `passed`, `failed` (non-zero exit), `timeout` or `exec_error`.
        kind: String,
        /// The command's exit status, when it had one.
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
    },
    /// A delegate step started a child run.
    ChildStarted {
        /// The delegate step that started it.
        step: String,
        /// The child's machine id.
        child: String,
    },
    /// A child run of a delegate step completed.
    ChildCompleted {
        /// The parent step whose child completed.
        step: String,
        /// The child's machine id.
        child: String,
        /// Whether the child reported success.
        ok: bool,
    },
    /// The run failed.
    Failed {
        /// The step that was in flight.
        step: String,
        /// The failure code.
        code: String,
        /// The failure message.
        message: String,
        /// The in-flight operation's id (a tool call's or a child run's),
        /// when the failure belongs to one.
        #[serde(skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
    },
    /// The run reached its terminal outcome.
    Outcome {
        /// The resolved outcome value.
        outcome: Value,
    },
    /// The goal of an agent step changed.
    Goal {
        /// The agent step.
        step: String,
        /// `set`, `turn`, `checked`, `changed`, `cleared`, `met` or
        /// `given_up`.
        change: String,
        /// The goal after the change.
        goal: Box<sven_vocab::goal::Goal>,
        /// The person who decided it, for a person's change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// A person gate asks a person and the run waits.
    PersonAsked {
        /// The gate step.
        step: String,
        /// The gate's name.
        gate: String,
        /// What the person is asked, resolved.
        instructions: String,
        /// What they are pointed at, resolved.
        evidence: Vec<String>,
        /// The role that decides, when the gate names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What is reviewed, resolved, when the gate names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<sven_vocab::ReviewSubject>,
    },
    /// A person answered a person gate.
    PersonAnswered {
        /// The gate step.
        step: String,
        /// The gate's name.
        gate: String,
        /// Their verdict.
        verdict: sven_vocab::PersonVerdict,
        /// What they found.
        findings: String,
        /// Who answered, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// Their comments on the subject.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        comments: Vec<sven_vocab::ReviewComment>,
    },
    /// The run continues a superseded one: what it carried over.
    Continued {
        /// The run it continues.
        from_run: String,
        /// The tasks carried over, by definition digest.
        carried: Vec<sven_vocab::CarriedTask>,
    },
    /// The walk skipped a task the run carried over.
    TaskCarried {
        /// The task's entry step.
        step: String,
        /// The task.
        task: String,
    },
    /// The run's loop changed and it stopped between tasks: it ended
    /// superseded.
    Superseded {
        /// The step it stopped before.
        step: String,
    },
    /// A task with an effect outside the machine was interrupted; the run
    /// waits for a person to decide what it did.
    Uncertain {
        /// The step the run waits at (the task's entry).
        step: String,
        /// The task.
        task: String,
    },
    /// A message step's verdict was taken (VRD-6): the model's `report` call,
    /// or its answer to the verdict turn.
    Verdict {
        /// The step's task.
        step: String,
        /// The item of a loop the step ran for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        /// Which attempt of the step.
        attempt: u64,
        /// `call` or `turn`.
        form: String,
        /// The verdict.
        verdict: sven_vocab::loop_calls::Verdict,
    },
    /// A field got a value from the model (FLD-13).
    Filled {
        /// The field.
        name: String,
        /// Who gave the value.
        source: sven_vocab::loop_plan::ValueSource,
        /// The model's one line of where it found it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_at: Option<String>,
        /// The step that was running.
        step: String,
        /// The start of the value (at most 400 characters).
        preview: String,
    },
    /// A step cannot go on without a person: the run rests (BLK-1).
    Blocked {
        /// The step.
        step: String,
        /// The authored task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// Why.
        reason: String,
    },
    /// A person decided what a Blocked step does.
    Unblocked {
        /// The authored task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// `redo`, `done` or `skip`.
        decision: sven_vocab::Resolution,
        /// Who decided, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// The loop rested at a boundary because a person paused it.
    Paused {
        /// The step it rests at.
        step: String,
    },
    /// A person resumed a paused loop.
    Resumed {
        /// The step it goes on at.
        step: String,
    },
    /// A person decided what an uncertain task did.
    UncertainResolved {
        /// The step the run waited at.
        step: String,
        /// The task.
        task: String,
        /// `done`, `redo` or `skip`.
        decision: sven_vocab::Resolution,
        /// Who decided, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}

/// The whole run state, serialized under [`RUN_STATE_FACT`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HarnessRunState {
    /// The step the walk is at (or just completed, while its side effect is
    /// in flight).
    pub current: String,
    /// Results stored so far, by step id.
    pub steps: BTreeMap<String, StepRecord>,
    /// The harness's own `facts` namespace.
    pub facts: BTreeMap<String, Value>,
    /// The run inputs (a copy of what the run was started with).
    pub inputs: Value,
    /// What I/O is in flight, if any.
    pub awaiting: Option<Waiting>,
    /// The in-flight side effect's identity.
    pub inflight: Option<Inflight>,
    /// The active agent loop, when an agent step's loop is running.
    pub agent: Option<AgentLoop>,
    /// Set when a resume interrupted work in flight: the next item boundary of
    /// a `reconcile: refresh` loop reads its collection again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reconcile_pending: bool,
    /// The progress of each `iterate` step that has begun, by step id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub iterations: BTreeMap<String, IterationState>,
    /// The delegated child in flight, when a delegate step is waiting.
    pub child: Option<ChildRun>,
    /// This run's delegation depth (a top-level run is at 1; a delegated
    /// child starts at its parent's depth + 1).
    pub delegate_depth: u64,
    /// How often the turn being asked has been asked again.
    #[serde(default, skip_serializing_if = "budget::is_zero")]
    pub turn_retries: u32,
    /// How many repair turns the schema'd answer being asked for has had.
    #[serde(default, skip_serializing_if = "budget::is_zero")]
    pub answer_repairs: u32,
    /// The pause before the next ask, in milliseconds.
    #[serde(default, skip_serializing_if = "budget::is_zero_ms")]
    pub retry_delay_ms: u64,
    /// The turn in flight was cut off at the output-token limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Why a watchdog cut the turn in flight short (the executor says so just
    /// before the cancel that ends the turn); `None` when none did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watchdog: Option<String>,
    /// The goal of the agent step that runs, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<goal::StepGoalState>,
    /// The turn of the conversation's agent a message step has in flight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conv: Option<ConversationTurn>,
    /// The step the run rests at while a person decides (BLK-1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked: Option<BlockedStep>,
    /// A person paused the loop: it rests at its next boundary (PLY-6).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pausing: bool,
    /// How many times each task has started, by task and item: the attempt
    /// a loop prompt names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attempts: BTreeMap<String, u64>,
    /// What a person sent while the run worked, not yet read by a model:
    /// the next model turn of an agent step carries it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<sven_vocab::turn::Steering>,
    /// What the parent run had left when it started this one: the child's own
    /// budgets can only be tighter.
    #[serde(default, skip_serializing_if = "Ceiling::is_open")]
    pub ceiling: Ceiling,
    /// The compiled plan's content digest, recorded when the run starts.
    /// A checkpoint carries it, and resuming refuses a document whose
    /// digest no longer matches — an edited harness cannot silently replace
    /// the version a run was checkpointed under.
    pub plan_digest: Option<String>,
    /// The bundle's content digest, when the run was built from one. A
    /// checkpoint pins it alongside the plan digest: an imported workflow is
    /// part of the program's meaning, so a resume that offers a different
    /// bundle is refused even when the plan itself is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_digest: Option<String>,
    /// The tasks with an effect outside the machine that were interrupted
    /// and that no person has decided on yet, by task, with the step each
    /// was interrupted at. The walk does not enter one; it waits.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub uncertain: BTreeMap<String, String>,
    /// The tasks a continuation carried over, with their definition digests:
    /// the walk goes on after each without running it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub carried: BTreeMap<String, String>,
    /// The run's loop changed: it ends superseded at the next step between
    /// tasks.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superseding: bool,
    /// Calls the permission gate holds for a person, oldest first: the
    /// first is being asked about, the rest wait their turn.
    #[serde(default)]
    pub approvals: Vec<HeldGate>,
    /// The structured execution trace: what the run did, in order.
    pub trace: Vec<TraceRecord>,
    /// Limit counters.
    pub counts: Counts,
}

impl HarnessRunState {
    /// Loads the run state from a context; a fresh state when none is there
    /// yet.
    #[must_use]
    pub fn load(ctx: &Context) -> Self {
        ctx.fact(RUN_STATE_FACT)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }

    /// Persists the run state into the context.
    pub fn store(&self, ctx: &mut Context) {
        if let Ok(v) = serde_json::to_value(self) {
            ctx.set_fact(RUN_STATE_FACT, v);
        }
    }

    /// Seeds a fresh run: clears all bookkeeping, stores the inputs, and
    /// points the walk at the plan's entry step.
    pub fn start(&mut self, plan: &HarnessPlan, inputs: &Value, bundle_digest: Option<&str>) {
        *self = Self {
            current: plan.entry.clone(),
            inputs: inputs.clone(),
            plan_digest: Some(plan.digest.clone()),
            bundle_digest: bundle_digest.map(str::to_string),
            // A top-level run is the whole delegation chain's depth 1;
            // delegated children reseed with their inherited depth.
            delegate_depth: 1,
            ceiling: Ceiling::default(),
            ..Self::default()
        };
    }

    /// Stores a step's result under `steps.<id>.value` and mirrors it into
    /// `facts.<store_as>` when the step declared a `store_as`.
    pub fn store_step_value(&mut self, step: &str, value: Value, store_as: Option<&str>) {
        self.steps.insert(
            step.to_string(),
            StepRecord {
                value: value.clone(),
            },
        );
        if let Some(name) = store_as {
            self.facts.insert(name.to_string(), value);
        }
    }

    /// Resolves a path against the run's namespaces.
    #[must_use]
    pub fn resolve_path(&self, path: &Path) -> Option<Value> {
        let segments = path.segments();
        let (head, rest) = (segments.first()?, &segments[1..]);
        match head.as_str() {
            // `steps.<id>` is the step's stored value, and so is the
            // canonical `steps.<id>.value`; `steps.<id>.<more>` indexes the
            // stored value (object keys, array indices).
            "steps" => {
                let id = rest.first()?;
                let value = &self.steps.get(id)?.value;
                match rest.get(1).map(String::as_str) {
                    None | Some("value") => descend(value, &rest[2.min(rest.len())..]),
                    _ => descend(value, &rest[1..]),
                }
            }
            // `facts`/`inputs` descend their JSON values.
            "facts" => descend(self.facts.get(rest.first()?)?, &rest[1..]),
            "inputs" => {
                if rest.is_empty() {
                    Some(self.inputs.clone())
                } else {
                    descend(self.inputs.get(rest.first()?)?, &rest[1..])
                }
            }
            // `env` resolves to nothing — a harness has no environment
            // namespace, and an absent value renders visibly in any
            // template rather than fabricating one.
            _ => None,
        }
    }

    /// The resolver every template and expression in this run evaluates
    /// against.
    pub fn resolver(&self) -> impl Fn(&Path) -> Option<Value> + '_ {
        move |path| self.resolve_path(path)
    }

    /// Renders a template: a single-hole template carries the referenced
    /// value's type through; any other renders to a string, with an
    /// unresolvable hole rendered visibly rather than silently emptied.
    #[must_use]
    pub fn resolve_template(&self, template: &Template) -> Value {
        if let Some(path) = template.single_hole() {
            return self.resolve_path(path).unwrap_or(Value::Null);
        }
        Value::String(template.render(&self.resolver()))
    }

    /// Resolves every template string inside a plan-carried JSON value
    /// (tool args, assign sets, delegate inputs, return values).
    #[must_use]
    pub fn resolve_value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => match Template::parse(text) {
                Ok(template) => self.resolve_template(&template),
                Err(_) => value.clone(),
            },
            Value::Array(items) => {
                Value::Array(items.iter().map(|v| self.resolve_value(v)).collect())
            }
            Value::Object(map) => Value::Object(
                map.iter()
                    .map(|(k, v)| (k.clone(), self.resolve_value(v)))
                    .collect(),
            ),
            other => other.clone(),
        }
    }

    /// Evaluates a branch condition against the run's namespaces.
    #[must_use]
    pub fn eval_expr(&self, expr: &Expr) -> bool {
        expr.eval(&self.resolver())
    }
}

/// Indexes `value` by the remaining path segments (object keys, array
/// indices).
fn descend(value: &Value, segments: &[String]) -> Option<Value> {
    let mut current = value.clone();
    for segment in segments {
        current = index_into(&current, segment)?;
    }
    Some(current)
}

fn index_into(value: &Value, segment: &str) -> Option<Value> {
    match value {
        Value::Object(map) => map.get(segment).cloned(),
        Value::Array(items) => segment
            .parse::<usize>()
            .ok()
            .and_then(|i| items.get(i).cloned()),
        _ => None,
    }
}
