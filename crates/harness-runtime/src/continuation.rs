// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Continuation of a superseded run (SL-SPEC-002 RUN-3).
//!
//! A loop changed while a run of it worked: the run stopped between tasks and
//! ended superseded. The new revision's run does not read the old run's
//! checkpoint (a checkpoint is never read against another plan digest); it
//! starts from a [`Continuation`], a new state built from the old one and
//! checked against the new plan before anything runs.
//!
//! A task is carried, its outputs and step results kept and the task not run
//! again, when all of these hold:
//!
//! - it completed in the old run (the walk went on to the step after it);
//! - its definition digest is the same in both plans (`task_digests`);
//! - it is not a loop and runs in none, it has one entry and one exit in the
//!   new plan, and every step of it in the old plan is in the new one;
//! - everything it reads is unchanged: a task it reads the output of is
//!   carried too, and every task that may write a variable it reads is
//!   carried (a digest covers only the task's own definition, so this is
//!   checked through the new plan view's bindings, to a fixed point);
//! - it is not uncertain.
//!
//! The continuation also keeps the variables only carried tasks write, the
//! model turns, tool calls and children the old run spent (so the declared
//! budgets are what is left), the steps the carried tasks took, the run's
//! inputs, the tasks that were uncertain (still uncertain), and references
//! to the earlier evidence: the runs before it and the files they published,
//! by digest.
//!
//! Swedish Embedded AB implements solutions for continuing long agent work
//! after its definition changed for its clients. If your team needs expertise
//! in resumable, verifiable agent workflows then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_harness_spec::plan_view::Binding;
use sven_harness_spec::vars::{var_fact, var_set_fact};
use sven_harness_spec::{HarnessPlan, PlanPrimitive};
use sven_vocab::harness::CarriedTask;
use sven_vocab::PublishedFile;

use crate::run::{Counts, HarnessRunState, StepRecord, TraceRecord};

/// The state a run of a new revision starts from when it continues a
/// superseded run. Serializable, so a host can keep it until the new run has
/// started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Continuation {
    /// The run it continues.
    pub from_run: String,
    /// The plan digest of the run it continues.
    pub from_plan_digest: String,
    /// The plan digest it was built for; it starts only a run of that plan.
    pub plan_digest: String,
    /// The tasks carried over, each with its definition digest.
    pub carried: Vec<CarriedTask>,
    /// The stored results of the carried tasks' steps, by step id.
    pub steps: BTreeMap<String, StepRecord>,
    /// The facts the carried tasks stored and the variables only they write.
    pub facts: BTreeMap<String, Value>,
    /// The run's inputs, as the old run had them.
    pub inputs: Value,
    /// What the old run spent of its declared budgets, and the steps the
    /// carried tasks took.
    pub counts: Counts,
    /// What the runs before spent on model calls, in millionths of a USD.
    #[serde(default)]
    pub spent_microusd: u64,
    /// The tasks still uncertain, with the step each was interrupted at.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub uncertain: BTreeMap<String, String>,
    /// The runs before this one, oldest first, the one it continues last:
    /// their journal entries and evidence stay where they are.
    pub earlier_runs: Vec<String>,
    /// The files the earlier runs published, by digest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub published: Vec<PublishedFile>,
}

/// Tasks a continuation runs again although the old run completed them
/// (SL-SPEC-014 RER-1, RER-2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Redo {
    /// The tasks to run again.
    pub tasks: BTreeSet<String>,
    /// Also run again the tasks that read what they make. When false they
    /// are carried as they were, and the pane marks them stale.
    pub with_stale: bool,
}

/// What a continuation is built from: the superseded run and the new plan.
pub struct SupersededRun<'a> {
    /// The superseded run's id.
    pub run: &'a str,
    /// The runs before it, oldest first.
    pub earlier_runs: &'a [String],
    /// The plan it ran.
    pub plan: &'a HarnessPlan,
    /// Its state where it stopped.
    pub state: &'a HarnessRunState,
    /// What it spent on model calls, in millionths of a USD.
    pub spent_microusd: u64,
}

impl Continuation {
    /// The continuation of `old` for a run of `new`, whose plan view's
    /// bindings are `bindings`.
    #[must_use]
    pub fn build(old: &SupersededRun<'_>, new: &HarnessPlan, bindings: &[Binding]) -> Self {
        Self::build_redoing(old, new, bindings, &Redo::default())
    }

    /// [`Self::build`], running the tasks of `redo` again.
    #[must_use]
    pub fn build_redoing(
        old: &SupersededRun<'_>,
        new: &HarnessPlan,
        bindings: &[Binding],
        redo: &Redo,
    ) -> Self {
        let carried = carried_tasks(old, new, bindings, redo);
        let ours = |step: &str| old.plan.task_of(step).is_some_and(|t| carried.contains(t));
        let steps: BTreeMap<String, StepRecord> = old
            .state
            .steps
            .iter()
            .filter(|(step, _)| ours(step))
            .map(|(step, record)| (step.clone(), record.clone()))
            .collect();
        let mut facts = BTreeMap::new();
        for step in old.plan.steps.keys().filter(|step| ours(step)) {
            for name in facts_stored_by(old.plan, step) {
                if let Some(value) = old.state.facts.get(&name) {
                    facts.insert(name, value.clone());
                }
            }
        }
        for variable in new.variables.keys() {
            let writers = writers_of(new, bindings, variable);
            if !writers.is_empty() && writers.iter().all(|w| carried.contains(w.as_str())) {
                for name in [var_fact(variable), var_set_fact(variable)] {
                    if let Some(value) = old.state.facts.get(&name) {
                        facts.insert(name, value.clone());
                    }
                }
            }
        }
        let carried_steps = old
            .state
            .trace
            .iter()
            .filter(|r| matches!(r, TraceRecord::StepStarted { step, .. } if ours(step)))
            .count() as u64;
        let mut uncertain = old.state.uncertain.clone();
        if let Some(task) = old.state.interrupted_external_task(old.plan) {
            uncertain.insert(task, old.state.current.clone());
        }
        uncertain.retain(|task, _| {
            new.no_retry.contains(task)
                && new.task_digests.get(task) == old.plan.task_digests.get(task)
        });
        let published = old
            .state
            .trace
            .iter()
            .filter_map(|r| match r {
                TraceRecord::Published { files, .. } => Some(files.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        let mut earlier_runs = old.earlier_runs.to_vec();
        earlier_runs.push(old.run.to_string());
        Self {
            from_run: old.run.to_string(),
            from_plan_digest: old.plan.digest.clone(),
            plan_digest: new.digest.clone(),
            carried: carried
                .iter()
                .map(|task| CarriedTask {
                    task: task.clone(),
                    digest: new.task_digests.get(task).cloned().unwrap_or_default(),
                })
                .collect(),
            steps,
            facts,
            inputs: old.state.inputs.clone(),
            counts: Counts {
                steps: carried_steps,
                ..old.state.counts
            },
            spent_microusd: old.spent_microusd,
            uncertain,
            earlier_runs,
            published,
        }
    }

    /// Checks the continuation against the plan it is to start: built for
    /// it, every carried task's digest is the plan's and the task can be
    /// skipped as a whole, every kept step result belongs to a carried task
    /// of the plan, every uncertain task is one with an outside effect, and
    /// no declared budget is already overspent.
    ///
    /// # Errors
    ///
    /// Every problem found, each in a sentence.
    pub fn check(&self, plan: &HarnessPlan) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        if self.plan_digest != plan.digest {
            problems.push(format!(
                "the continuation was built for plan {}, not {}",
                self.plan_digest, plan.digest
            ));
        }
        let loops = plan.loop_tasks();
        let carried: BTreeSet<&str> = self.carried.iter().map(|c| c.task.as_str()).collect();
        for CarriedTask { task, digest } in &self.carried {
            if plan.task_digests.get(task) != Some(digest) {
                problems.push(format!("task `{task}` is not the task that completed"));
            } else if loops.contains(task.as_str())
                || plan.task_entry(task).is_none()
                || plan.task_exit(task).is_none()
            {
                problems.push(format!("task `{task}` cannot be carried as a whole"));
            }
        }
        for step in self.steps.keys() {
            if !plan.task_of(step).is_some_and(|t| carried.contains(t)) {
                problems.push(format!("step `{step}` is not a step of a carried task"));
            }
        }
        for task in self.uncertain.keys() {
            if !plan.no_retry.contains(task) {
                problems.push(format!("uncertain task `{task}` has no outside effect"));
            }
        }
        let limits = plan.limits.as_ref();
        let over = |spent: u64, limit: Option<u64>| limit.is_some_and(|limit| spent > limit);
        for (what, spent, limit) in [
            (
                "model turns",
                self.counts.model_turns,
                limits.and_then(|l| l.max_model_turns),
            ),
            (
                "tool calls",
                self.counts.tool_calls,
                limits.and_then(|l| l.max_tool_calls),
            ),
            (
                "cost",
                self.spent_microusd,
                limits.and_then(|l| l.max_cost_microusd),
            ),
        ] {
            if over(spent, limit) {
                problems.push(format!("the {what} budget is already overspent"));
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// Seeds a fresh run state with what the continuation carries.
    pub(crate) fn seed(&self, state: &mut HarnessRunState) {
        state.steps.extend(self.steps.clone());
        state.facts.extend(self.facts.clone());
        state.counts = self.counts;
        state.uncertain = self.uncertain.clone();
        state.carried = self
            .carried
            .iter()
            .map(|c| (c.task.clone(), c.digest.clone()))
            .collect();
        state.trace.push(TraceRecord::Continued {
            from_run: self.from_run.clone(),
            carried: self.carried.clone(),
        });
    }
}

/// The tasks a continuation carries (see the module's rules).
fn carried_tasks(
    old: &SupersededRun<'_>,
    new: &HarnessPlan,
    bindings: &[Binding],
    redo: &Redo,
) -> BTreeSet<String> {
    // Tasks run again whose readers are carried anyway (left stale).
    let leave: BTreeSet<&str> = if redo.with_stale {
        BTreeSet::new()
    } else {
        redo.tasks.iter().map(String::as_str).collect()
    };
    let loops: BTreeSet<&str> = old
        .plan
        .loop_tasks()
        .union(&new.loop_tasks())
        .copied()
        .collect();
    let mut carried: BTreeSet<String> = old
        .plan
        .task_digests
        .iter()
        .filter(|(task, digest)| {
            new.task_digests.get(*task) == Some(*digest)
                && !redo.tasks.contains(task.as_str())
                && !loops.contains(task.as_str())
                && !old.state.uncertain.contains_key(*task)
                && new.task_entry(task).is_some()
                && new.task_exit(task).is_some()
                && old
                    .plan
                    .steps
                    .keys()
                    .filter(|step| old.plan.task_of(step) == Some(task.as_str()))
                    .all(|step| new.steps.contains_key(step))
                && completed(old.plan, old.state, task)
        })
        .map(|(task, _)| task.clone())
        .collect();
    loop {
        let before = carried.len();
        let keep: BTreeSet<String> = carried
            .iter()
            .filter(|task| {
                bindings
                    .iter()
                    .filter(|b| b.to == **task)
                    .all(|b| source_unchanged(new, bindings, &b.from, &carried, &leave))
            })
            .cloned()
            .collect();
        carried = keep;
        if carried.len() == before {
            return carried;
        }
    }
}

/// Whether what a binding reads from is unchanged in the continuation.
fn source_unchanged(
    new: &HarnessPlan,
    bindings: &[Binding],
    from: &str,
    carried: &BTreeSet<String>,
    leave: &BTreeSet<&str>,
) -> bool {
    if from.starts_with("$input/") {
        return true;
    }
    let same = |task: &str| carried.contains(task) || leave.contains(task);
    match from.strip_prefix("$variable/") {
        Some(variable) => writers_of(new, bindings, variable).iter().all(|w| same(w)),
        None => same(from),
    }
}

/// The tasks that may set `variable`: those the bindings say may, and those
/// whose gate captures into it.
fn writers_of(plan: &HarnessPlan, bindings: &[Binding], variable: &str) -> BTreeSet<String> {
    let target = format!("$variable/{variable}");
    let mut writers: BTreeSet<String> = bindings
        .iter()
        .filter(|b| b.to == target && !b.from.starts_with('$'))
        .map(|b| b.from.clone())
        .collect();
    for (id, step) in &plan.steps {
        if let PlanPrimitive::Gate {
            capture: Some(name),
            ..
        } = &step.primitive
        {
            if name == variable {
                writers.extend(plan.task_of(id).map(str::to_string));
            }
        }
    }
    writers
}

/// Whether `task` completed in a run that rests in `state`: after the last
/// step of it that started, the walk went to the step after the task.
fn completed(plan: &HarnessPlan, state: &HarnessRunState, task: &str) -> bool {
    if state.carried.contains_key(task) {
        // Carried into this run from an earlier one: it completed there.
        return true;
    }
    let Some(exit) = plan.task_exit(task) else {
        return false;
    };
    let started: Vec<&str> = state
        .trace
        .iter()
        .filter_map(|r| match r {
            TraceRecord::StepStarted { step, .. } => Some(step.as_str()),
            _ => None,
        })
        .collect();
    let Some(last) = started.iter().rposition(|s| plan.task_of(s) == Some(task)) else {
        return false;
    };
    match started.get(last + 1) {
        Some(next) => *next == exit,
        None => state.current == exit && state.awaiting.is_none(),
    }
}

/// The facts a step stores: its result's name, its agent's stop reason and
/// call pool, a gate's captured variable, and what an `assign` sets.
fn facts_stored_by(plan: &HarnessPlan, step: &str) -> Vec<String> {
    let Some(step) = plan.steps.get(step) else {
        return Vec::new();
    };
    let value = serde_json::to_value(&step.primitive).unwrap_or(Value::Null);
    let mut names: Vec<String> = ["store_as", "stop_as", "pool"]
        .iter()
        .filter_map(|key| value.get(*key).and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    if let Some(Value::Object(set)) = value.get("set") {
        names.extend(set.keys().cloned());
    }
    names
}

impl HarnessRunState {
    /// The task with an effect outside the machine (`effect: external`) this
    /// state rests inside after it acted, if any: one of its steps
    /// completed, a tool call of it is in flight, or its agent loop has
    /// proposed or run tools. Its effect may or may not have happened. A task
    /// already uncertain is not named again.
    #[must_use]
    pub fn interrupted_external_task(&self, plan: &HarnessPlan) -> Option<String> {
        let task = plan
            .task_of(&self.current)
            .filter(|task| plan.no_retry.contains(*task) && !self.uncertain.contains_key(*task))?;
        let ours = |step: &str| plan.task_of(step) == Some(task);
        let completed = self
            .trace
            .iter()
            .any(|record| matches!(record, TraceRecord::StepCompleted { step, .. } if ours(step)));
        let calling = self
            .inflight
            .as_ref()
            .is_some_and(|inflight| inflight.call_id.is_some() && ours(&inflight.step));
        let looping = self.agent.as_ref().is_some_and(|agent| {
            ours(&agent.step) && (!agent.pending.is_empty() || agent.rounds > 1)
        });
        (completed || calling || looping).then(|| task.to_string())
    }
}
