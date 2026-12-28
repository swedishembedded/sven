// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The compiled harness plan.
//!
//! [`HarnessPlan`] is what a validated [`HarnessSpec`](crate::HarnessSpec)
//! compiles into: a canonical, deterministic form of the program plus its
//! content digest. The digest is the run-time pin - a resumed run rejects a
//! plan whose digest no longer matches what it was started with - so it is
//! computed over a *canonical serialization* (map keys sorted, whitespace
//! normalized), which makes it invariant to YAML key order and formatting
//! and sensitive to any change in program meaning.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::expr::Template;
use crate::source_map::{SourceRef, TaskLine};
use crate::steps::{HarnessSpec, StepDecoding, StepSpec};

/// The compiled-plan format version, stamped into the digest input so plans
/// from different compiler generations can never collide.
pub const PLAN_FORMAT_VERSION: &str = "harness-plan/2";

/// A compiled, canonical harness program.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HarnessPlan {
    /// The harness's name.
    pub name: String,
    /// The `api_version` the plan was compiled from.
    pub api_version: String,
    /// The entry step id.
    pub entry: String,
    /// Declared inputs, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<std::collections::BTreeMap<String, crate::steps::InputValue>>,
    /// Declared outputs, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outputs: Option<std::collections::BTreeMap<String, crate::steps::InputValue>>,
    /// Named JSON Schemas, by name. A `predict` step's `schema` names one;
    /// the runtime sends it as the turn's response format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schemas: Option<std::collections::BTreeMap<String, serde_json::Value>>,
    /// Run variables, by name.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub variables: std::collections::BTreeMap<String, crate::vars::VariableDecl>,
    /// Declared capabilities, sorted, deduplicated.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Declared limits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<PlanLimits>,
    /// The tool profile the workflow declared (`none`, `coding`, `compact`):
    /// what the host must provide for the plan's agent steps. Absent in
    /// version 1 plans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Where the run's private directory lives, as a template over inputs,
    /// when the document names one (`execution.scratchpad`). Absent, the host
    /// chooses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scratchpad: Option<String>,
    /// Where each generated step came from in the authored document.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub source_map: std::collections::BTreeMap<String, SourceRef>,
    /// The tasks whose work has an effect outside the machine
    /// (`effect: external`, or the earlier `retry: never`): a run interrupted inside one is
    /// not resumed into it.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub no_retry: std::collections::BTreeSet<String>,
    /// The digest of each authored task's definition, by task name (its
    /// stable id). Derived from the same document as the steps, so it is
    /// left out of [`Self::digest`], which keeps the value it always had.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub task_digests: std::collections::BTreeMap<String, String>,
    /// The authored tasks in order, for a loop prompt's header (SL-SPEC-014
    /// AWR-1). Left out of [`Self::digest`] like the task digests.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub task_lines: Vec<TaskLine>,
    /// `conversation` when some message turn is taken in the thread the run
    /// was started on: the run is driven from a conversation, so what cannot
    /// go on is Blocked, not failed. Absent for every plan that never said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<crate::steps::StepContext>,
    /// The steps, in canonical (sorted) order.
    pub steps: std::collections::BTreeMap<String, PlanStep>,
    /// Lowercase hex SHA-256 of the canonical form.
    pub digest: String,
}

/// A template parsed from text the validator has already accepted.
fn parsed(text: &str) -> Template {
    Template::parse(text).unwrap_or_else(|_| Template::empty())
}

pub use crate::plan_parts::{PlanGateStep, PlanIteration, PlanLimits, PlanSubject};

/// A compiled step: the primitive plus its resolved successor edges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PlanStep {
    /// The step's id.
    pub id: String,
    /// The primitive, canonicalized.
    pub primitive: PlanPrimitive,
}

/// The compiled form of each primitive - resolved references, canonical
/// templates. Same variants as [`StepSpec`](crate::StepSpec); this is the
/// plan-side twin, so the compiler's output is explicit about what was
/// validated and resolved rather than re-borrowing the spec.

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum PlanPrimitive {
    /// Compiled `predict`.
    Predict {
        /// The prompt template, parsed.
        prompt: Template,
        /// Optional schema name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        schema: Option<String>,
        /// Where to store the answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// The conversation the turn is in, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<Template>,
        /// The system message the conversation starts with, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system: Option<Template>,
        /// Decoding settings.
        #[serde(default, skip_serializing_if = "StepDecoding::is_empty")]
        decoding: StepDecoding,
        /// The model role that answers the step's turns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What the prompt is, for the record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
        /// Repair turns a truncated or unparseable schema'd answer earns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repair_attempts: Option<u32>,
        /// A number input that lowers `repair_attempts` at run time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repair_limit_input: Option<String>,
        /// Where an answer that stays unusable ends the step instead of the
        /// run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on_unusable_answer: Option<String>,
        /// Successor.
        then: String,
    },
    /// Compiled `agent`.
    Agent {
        /// The instruction template, parsed.
        prompt: Template,
        /// Tool allowlist for the step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tools: Option<Vec<String>>,
        /// Where to store the final text.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// The conversation the step's turns are in, parsed (version 2
        /// plans only; absent, the run's shared conversation).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        conversation: Option<Template>,
        /// The variables the step's agent may read or set.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        vars: std::collections::BTreeMap<String, crate::vars::VarAccess>,
        /// The system message the step's conversation starts with, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system: Option<Template>,
        /// Decoding settings.
        #[serde(default, skip_serializing_if = "StepDecoding::is_empty")]
        decoding: StepDecoding,
        /// The model role that answers the step's turns.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What the prompt is, for the record.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<String>,
        /// Where the loop's stop status is recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_as: Option<String>,
        /// The fact holding the calls the step may still make.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pool: Option<String>,
        /// Sets the pool when the step starts, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allowance: Option<Template>,
        /// The repeated answers that end the loop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_repeated_results: Option<u32>,
        /// Files attached to the prompt, parsed.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attach: Vec<Template>,
        /// The standing goal of the step's agent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<crate::steps::StepGoal>,
        /// Where the step's turns are taken; absent is `own`, so a plan
        /// that never said keeps its digest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<crate::steps::StepContext>,
        /// What is true when the step is done, when the model's verdict
        /// decides it (a template, parsed).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verdict: Option<Box<Template>>,
        /// Successor.
        then: String,
    },
    /// Compiled `verify`.
    Verify {
        /// The verifier spec as typed JSON.
        spec: serde_json::Value,
        /// Where to store the verdict.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// Successor.
        then: String,
    },
    /// Compiled `assign`.
    Assign {
        /// Values to store.
        set: std::collections::BTreeMap<String, serde_json::Value>,
        /// Successor.
        then: String,
    },
    /// Compiled `branch`.
    Branch {
        /// The condition, parsed.
        on: crate::expr::Expr,
        /// Successor when true.
        when_true: String,
        /// Successor when false.
        when_false: String,
    },
    /// Compiled `delegate`.
    Delegate {
        /// The harness to run: its name in the package.
        target: String,
        /// The child input.
        input: serde_json::Value,
        /// Where to store the result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// Successor.
        then: String,
    },
    /// Compiled `return`.
    Return {
        /// The output value.
        value: serde_json::Value,
    },
    /// Compiled `fail`.
    Fail {
        /// The failure code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        /// The failure message template, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<Template>,
    },
    /// Compiled `iterate` .
    Iterate {
        /// What repeats and how it is bounded.
        iteration: PlanIteration,
        /// First step of the body.
        body: String,
        /// Successor once the loop is finished.
        then: String,
        /// Successor when an `until` loop is exhausted; empty otherwise.
        on_exhausted: String,
        /// Where the summary is stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
    },
    /// Compiled `publish` .
    Publish {
        /// The task whose files these are.
        task: String,
        /// The files, workspace-relative path templates, parsed.
        files: Vec<Template>,
        /// The next step.
        then: String,
    },
    /// Compiled `person`.
    Person {
        /// The gate's name, which an answer names.
        gate: String,
        /// What the person is asked, parsed.
        instructions: Template,
        /// What they are pointed at, parsed.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        evidence: Vec<Template>,
        /// The role that decides, when the gate names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What is reviewed, parsed, when the gate names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<PlanSubject>,
        /// Where the typed result is stored.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// Successor on an acceptance.
        then: String,
        /// Successor on a rejection.
        on_reject: String,
        /// Successor on a block.
        on_block: String,
    },
    /// Compiled `gate` .
    Gate {
        /// The commands, run in order, each an argv of templates.
        steps: Vec<PlanGateStep>,
        /// Variables set for the commands, name to template.
        #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        env: std::collections::BTreeMap<String, Template>,
        /// The most seconds the command may run.
        timeout_secs: u64,
        /// The working directory, relative to the workspace root.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        /// The run input that names a trusted directory outside the
        /// workspace to run in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd_input: Option<String>,
        /// How much of the end of each output stream the result keeps.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output_bytes: Option<u64>,
        /// Where to store the typed gate result.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        store_as: Option<String>,
        /// What the command reads on standard input, parsed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stdin: Option<Template>,
        /// The variable a passing gate's standard output is stored in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capture: Option<String>,
        /// Successor when the gate passed.
        then: String,
        /// Successor when it did not.
        on_fail: String,
    },
}

/// A step's way out: the step it leads to and which outcome takes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanEdge<'a> {
    /// The successor step.
    pub to: &'a str,
    /// The outcome that takes this edge (`true`, `passes`, `body`, ...);
    /// empty for an unconditional one.
    pub label: &'static str,
}

impl PlanPrimitive {
    /// Every edge out of the step, in the order the runtime prefers them.
    #[must_use]
    pub fn edges(&self) -> Vec<PlanEdge<'_>> {
        fn edge<'a>(to: &'a str, label: &'static str) -> PlanEdge<'a> {
            PlanEdge { to, label }
        }
        match self {
            // A goal's check runs inside the step, and a goal given up on
            // leaves it for its own failure.
            Self::Agent {
                then,
                goal: Some(goal),
                ..
            } => std::iter::once(edge(then, ""))
                .chain(goal.check.iter().map(|check| edge(check, "goal_check")))
                .chain(std::iter::once(edge(&goal.on_given_up, "given_up")))
                .collect(),
            Self::Predict { then, .. }
            | Self::Agent { then, .. }
            | Self::Verify { then, .. }
            | Self::Assign { then, .. }
            | Self::Delegate { then, .. }
            | Self::Publish { then, .. } => vec![edge(then, "")],
            Self::Branch {
                when_true,
                when_false,
                ..
            } => vec![edge(when_true, "true"), edge(when_false, "false")],
            Self::Gate { then, on_fail, .. } => vec![edge(then, "passes"), edge(on_fail, "fails")],
            Self::Person {
                then,
                on_reject,
                on_block,
                ..
            } => vec![
                edge(then, "passes"),
                edge(on_reject, "fails"),
                edge(on_block, "blocked"),
            ],
            Self::Iterate {
                body,
                then,
                on_exhausted,
                ..
            } => [(body, "body"), (then, "done"), (on_exhausted, "exhausted")]
                .into_iter()
                .filter(|(id, _)| !id.is_empty())
                .map(|(id, label)| edge(id, label))
                .collect(),
            Self::Return { .. } | Self::Fail { .. } => Vec::new(),
        }
    }

    /// The primitive's name in the plan language (`agent`, `gate`, ...).
    #[must_use]
    pub fn word(&self) -> String {
        serde_json::to_value(self)
            .ok()
            .and_then(|v| {
                v.get("kind")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_default()
    }
}

impl HarnessPlan {
    /// The step for `id`, if it exists.
    #[must_use]
    pub fn step(&self, id: &str) -> Option<&PlanStep> {
        self.steps.get(id)
    }

    /// Whether a run of this plan can ask a model: it has an agent or predict
    /// step, or delegates to a child run, which may. A plan that does not
    /// needs no model to run.
    #[must_use]
    pub fn takes_model_turns(&self) -> bool {
        self.steps.values().any(|step| {
            matches!(
                step.primitive,
                PlanPrimitive::Predict { .. }
                    | PlanPrimitive::Agent { .. }
                    | PlanPrimitive::Delegate { .. }
            )
        })
    }

    /// The model roles this plan's turns name: what a host must map to a
    /// provider before the plan can run. A turn without a role uses the
    /// host's default model and adds nothing here. Imported workflows are
    /// plans of their own.
    #[must_use]
    pub fn model_roles(&self) -> std::collections::BTreeSet<&str> {
        self.steps
            .values()
            .filter_map(|step| match &step.primitive {
                PlanPrimitive::Predict { role, .. } | PlanPrimitive::Agent { role, .. } => {
                    role.as_deref()
                }
                _ => None,
            })
            .collect()
    }

    /// The model role that answers each conversation whose name is fixed in
    /// the plan: every turn of it names that role. A conversation whose turns
    /// name different roles, or whose name is only known at run time (one
    /// per loop item), is not listed.
    #[must_use]
    pub fn conversation_roles(&self) -> std::collections::BTreeMap<String, String> {
        let mut roles: std::collections::BTreeMap<String, Option<String>> =
            std::collections::BTreeMap::new();
        for step in self.steps.values() {
            let (PlanPrimitive::Predict {
                role,
                conversation: Some(conversation),
                ..
            }
            | PlanPrimitive::Agent {
                role,
                conversation: Some(conversation),
                ..
            }) = &step.primitive
            else {
                continue;
            };
            let Some(name) = conversation.literal() else {
                continue;
            };
            let entry = roles.entry(name).or_insert_with(|| role.clone());
            if *entry != *role {
                *entry = None;
            }
        }
        roles
            .into_iter()
            .filter_map(|(name, role)| Some((name, role?)))
            .collect()
    }

    /// The steps reachable from the entry in breadth-first order, then any
    /// unreachable ones (a plan may keep them) in id order.
    #[must_use]
    pub fn walk_order(&self) -> Vec<&str> {
        let mut seen = std::collections::BTreeSet::new();
        let mut order = Vec::new();
        let mut queue = std::collections::VecDeque::from([self.entry.as_str()]);
        while let Some(id) = queue.pop_front() {
            if !seen.insert(id) {
                continue;
            }
            let Some(step) = self.step(id) else { continue };
            order.push(id);
            queue.extend(
                step.primitive
                    .edges()
                    .into_iter()
                    .filter_map(|e| self.steps.get_key_value(e.to).map(|(key, _)| key.as_str())),
            );
        }
        order.extend(
            self.steps
                .keys()
                .map(String::as_str)
                .filter(|id| !seen.contains(id)),
        );
        order
    }

    /// Computes the canonical digest of a plan-shaped value: canonical JSON
    /// (sorted keys - `serde_json` with the `preserve_order` feature off is
    /// a `BTreeMap` under the hood) over a tagged envelope.
    #[must_use]
    pub fn canonical_digest(value: &serde_json::Value) -> String {
        Self::digest_of_value(value)
    }

    fn digest_of_value(value: &serde_json::Value) -> String {
        let envelope = serde_json::json!({
            "format": PLAN_FORMAT_VERSION,
            "plan": value,
        });
        let mut hasher = Sha256::new();
        // serde_json::to_string on a Value with sorted maps is canonical:
        // no whitespace, keys in sorted order, numbers in serde_json's
        // canonical form.
        hasher.update(serde_json::to_string(&envelope).unwrap_or_default());
        format!("{:x}", hasher.finalize())
    }
}

/// Compiles a validated spec into a plan. Validation has already run; this
/// only canonicalizes and digests.
#[must_use]
pub fn compile(spec: &HarnessSpec) -> HarnessPlan {
    let steps: std::collections::BTreeMap<String, PlanStep> = spec
        .steps
        .iter()
        .map(|(id, step)| (id.clone(), compile_step(id, step)))
        .collect();
    let capabilities: Vec<String> = spec
        .capabilities
        .as_ref()
        .map(|caps| {
            let mut names: Vec<String> = caps.iter().map(|c| c.0.clone()).collect();
            names.sort();
            names.dedup();
            names
        })
        .unwrap_or_default();
    let limits = spec.limits.as_ref().map(|l| PlanLimits {
        max_steps: l.max_steps,
        max_model_turns: l.max_model_turns,
        max_tool_calls: l.max_tool_calls,
        max_tool_calls_input: l.max_tool_calls_input.clone(),
        max_delegate_depth: l.max_delegate_depth,
        max_cost_microusd: l.max_cost_microusd,
    });

    let mut plan = HarnessPlan {
        name: spec.name.clone(),
        api_version: spec.api_version.clone(),
        entry: spec.entry.clone(),
        inputs: spec.inputs.clone(),
        outputs: spec.outputs.clone(),
        schemas: spec.schemas.clone(),
        variables: spec.variables.clone(),
        capabilities,
        limits,
        profile: spec.lowering.as_ref().map(|l| l.profile.clone()),
        scratchpad: spec.lowering.as_ref().and_then(|l| l.scratchpad.clone()),
        source_map: spec
            .lowering
            .as_ref()
            .map(|l| l.source_map.clone())
            .unwrap_or_default(),
        no_retry: spec
            .lowering
            .as_ref()
            .map(|l| l.no_retry.clone())
            .unwrap_or_default(),
        task_digests: spec
            .lowering
            .as_ref()
            .map(|l| l.task_digests.clone())
            .unwrap_or_default(),
        task_lines: spec
            .lowering
            .as_ref()
            .map(|l| l.task_lines.clone())
            .unwrap_or_default(),
        context: spec
            .lowering
            .as_ref()
            .filter(|l| l.conversation)
            .map(|_| crate::steps::StepContext::Conversation),
        steps,
        // Placeholder, replaced below.
        digest: String::new(),
    };
    plan.digest = canonical_digest_of_plan(&plan);
    plan
}

/// The digest of a plan: over its canonical serialization without the
/// (self-referential) digest field itself.
#[must_use]
pub fn canonical_digest_of_plan(plan: &HarnessPlan) -> String {
    // Serialize the plan with the digest and the task digests dropped.
    let mut value = serde_json::to_value(plan).unwrap_or(serde_json::Value::Null);
    if let serde_json::Value::Object(map) = &mut value {
        map.remove("digest");
        map.remove("task_digests");
        map.remove("task_lines");
    }
    HarnessPlan::digest_of_value(&value)
}

/// Compiles one step. Every parse here is guaranteed to succeed: validation
/// has already accepted the document, so a `Template`/`Expr` parse failure
/// would mean the validator and the compiler disagree - the fallbacks keep
/// that from ever becoming a panic, and the plan degrades visibly (an empty
/// template renders as text, an always-false branch) rather than inventing
/// control flow.
fn compile_step(id: &str, step: &StepSpec) -> PlanStep {
    let primitive = match step {
        StepSpec::Predict(p) => PlanPrimitive::Predict {
            prompt: Template::parse(&p.prompt).unwrap_or_else(|_| Template::empty()),
            schema: p.schema.clone(),
            store_as: p.store_as.clone(),
            conversation: p
                .conversation
                .as_deref()
                .and_then(|t| Template::parse(t).ok()),
            system: p.system.as_deref().and_then(|t| Template::parse(t).ok()),
            decoding: p.decoding.clone(),
            origin: p.origin.clone(),
            role: p.role.clone(),
            repair_attempts: p.repair_attempts,
            repair_limit_input: p.repair_limit_input.clone(),
            on_unusable_answer: p.on_unusable_answer.clone(),
            then: p.then.clone(),
        },
        StepSpec::Agent(a) => PlanPrimitive::Agent {
            prompt: Template::parse(&a.prompt).unwrap_or_else(|_| Template::empty()),
            tools: a.tools.clone(),
            store_as: a.store_as.clone(),
            vars: a.vars.clone(),
            conversation: a
                .conversation
                .as_deref()
                .and_then(|t| Template::parse(t).ok()),
            system: a.system.as_deref().and_then(|t| Template::parse(t).ok()),
            decoding: a.decoding.clone(),
            origin: a.origin.clone(),
            role: a.role.clone(),
            stop_as: a.stop_as.clone(),
            pool: a.pool.clone(),
            allowance: a.allowance.as_deref().and_then(|t| Template::parse(t).ok()),
            max_repeated_results: a.max_repeated_results,
            attach: a
                .attach
                .iter()
                .filter_map(|t| Template::parse(t).ok())
                .collect(),
            goal: a.goal.clone(),
            context: a.context.filter(|c| c.is_conversation()),
            verdict: a
                .verdict
                .as_deref()
                .and_then(|t| Template::parse(t).ok())
                .map(Box::new),
            then: a.then.clone(),
        },
        StepSpec::Verify(v) => PlanPrimitive::Verify {
            spec: v.spec.clone(),
            store_as: v.store_as.clone(),
            then: v.then.clone(),
        },
        StepSpec::Assign(a) => PlanPrimitive::Assign {
            set: a.set.clone(),
            then: a.then.clone(),
        },
        StepSpec::Branch(b) => PlanPrimitive::Branch {
            on: crate::expr::Expr::parse_value(&b.on).unwrap_or(crate::expr::Expr::truthy_false()),
            when_true: b.when_true.clone(),
            when_false: b.when_false.clone(),
        },
        StepSpec::Delegate(d) => PlanPrimitive::Delegate {
            target: d.target.clone(),
            input: d.input.clone(),
            store_as: d.store_as.clone(),
            then: d.then.clone(),
        },
        StepSpec::Return(r) => PlanPrimitive::Return {
            value: r.value.clone(),
        },
        StepSpec::Fail(f) => PlanPrimitive::Fail {
            code: f.code.clone(),
            message: f.message.as_deref().and_then(|m| Template::parse(m).ok()),
        },
        StepSpec::Iterate(i) => PlanPrimitive::Iterate {
            // Validation has ensured exactly one of the two is present.
            iteration: match (&i.for_each, &i.until) {
                (Some(f), _) => PlanIteration::ForEach {
                    source: f.source.clone(),
                    id: f.id.clone(),
                    max_items: f.max_items,
                    reconcile: f.reconcile,
                    covers: f
                        .covers
                        .iter()
                        .map(|c| Template::parse(c).unwrap_or_else(|_| Template::empty()))
                        .collect(),
                },
                (_, Some(u)) => PlanIteration::Until {
                    max_iterations: u.max_iterations,
                    max_iterations_input: u.max_iterations_input.clone(),
                },
                _ => PlanIteration::Until {
                    max_iterations: 0,
                    max_iterations_input: None,
                },
            },
            body: i.body.clone(),
            then: i.then.clone(),
            on_exhausted: i.on_exhausted.clone().unwrap_or_default(),
            store_as: i.store_as.clone(),
        },
        StepSpec::Gate(g) => PlanPrimitive::Gate {
            steps: g
                .steps
                .iter()
                .map(|step| PlanGateStep {
                    name: step.name.clone(),
                    argv: step.argv.iter().map(|arg| parsed(arg)).collect(),
                })
                .collect(),
            env: g
                .env
                .iter()
                .map(|(name, value)| (name.clone(), parsed(value)))
                .collect(),
            timeout_secs: g.timeout,
            cwd: g.cwd.clone(),
            cwd_input: g.cwd_input.clone(),
            output_bytes: g.output_bytes,
            stdin: g.stdin.as_deref().and_then(|t| Template::parse(t).ok()),
            store_as: g.store_as.clone(),
            capture: g.capture.clone(),
            then: g.then.clone(),
            on_fail: g.on_fail.clone(),
        },
        StepSpec::Person(p) => PlanPrimitive::Person {
            gate: p.gate.clone(),
            instructions: parsed(&p.instructions),
            evidence: p.evidence.iter().map(|e| parsed(e)).collect(),
            role: p.role.clone(),
            subject: p.subject.as_ref().map(|s| {
                let (kind, of) = s.parts();
                PlanSubject {
                    kind,
                    of: parsed(of),
                }
            }),
            store_as: p.store_as.clone(),
            then: p.then.clone(),
            on_reject: p.on_reject.clone(),
            on_block: p.on_block.clone(),
        },
        StepSpec::Publish(p) => PlanPrimitive::Publish {
            task: p.task.clone(),
            files: p.files.iter().map(|file| parsed(file)).collect(),
            then: p.then.clone(),
        },
    };
    PlanStep {
        id: id.to_string(),
        primitive,
    }
}
