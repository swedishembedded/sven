// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Uncertain tasks (SL-SPEC-002 RUN-6): a task declared `effect: external`
//! that was interrupted after it acted may or may not have had its effect (a
//! push, a deployment, a message). It is never run again by itself.
//!
//! A host that resumes such a run sends [`UNCERTAIN_SIGNAL`] naming the
//! task; a continuation names it in the run's seed. Either way the task is
//! kept in the run state's `uncertain` set, and when the walk would enter
//! it the run records [`TraceRecord::Uncertain`] and waits in
//! [`HarnessState::WaitingForPerson`] with nothing in flight, so a checkpoint
//! taken there resumes waiting. A person's decision ([`RESOLVE_SIGNAL`]) is
//! recorded as [`TraceRecord::UncertainResolved`]: `redo` runs the task again
//! as a new attempt, `done` and `skip` go on after it.
//!
//! Swedish Embedded AB implements solutions for agent workflows that never
//! repeat a deployment or a message by accident, for its clients. If your
//! team needs expertise in agent runs with outside effects then you can
//! procure our services by sending an email to info@swedishembedded.com.

use serde_json::Value;
use sven_hsm::{Context, Reaction};
use sven_vocab::Resolution;
#[cfg(doc)]
use sven_vocab::{RESOLVE_SIGNAL, UNCERTAIN_SIGNAL};

use super::HarnessMachine;
use crate::run::{HarnessRunState, Inflight, TraceRecord, Waiting};
use crate::state::HarnessState;

impl HarnessMachine {
    /// The host says a resumed run's task `{task}` was interrupted after it
    /// acted: whatever was in flight is dropped (it is not asked again), the
    /// task becomes uncertain and the run waits at its entry. A task that has
    /// no outside effect, or no single entry, changes nothing.
    pub(super) fn on_uncertain(
        &mut self,
        payload: &Value,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(task) = payload.get("task").and_then(Value::as_str) else {
            return Reaction::Ignored;
        };
        let plan = self.run.plan();
        let Some(entry) = plan
            .task_entry(task)
            .filter(|_| plan.no_retry.contains(task))
            .map(str::to_string)
        else {
            return Reaction::Ignored;
        };
        let mut run = self.run_state(ctx);
        let interrupted = run
            .inflight
            .take()
            .map_or_else(|| run.current.clone(), |inflight| inflight.step);
        run.awaiting = None;
        run.agent = None;
        run.goal = None;
        run.approvals.clear();
        run.uncertain.insert(task.to_string(), interrupted);
        run.current = entry;
        self.execute_current(&mut run, ctx)
    }

    /// Whether the walk standing at `step` is at an uncertain task: then it
    /// waits for a person instead of running it.
    pub(super) fn uncertain_task(&self, run: &HarnessRunState, step: &str) -> Option<String> {
        let task = self.run.plan().task_of(step)?;
        run.uncertain.contains_key(task).then(|| task.to_string())
    }

    /// Waits for a person to decide what the uncertain `task` did.
    pub(super) fn wait_on_uncertain(
        &mut self,
        run: &mut HarnessRunState,
        task: String,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let step = run.current.clone();
        run.trace.push(TraceRecord::Uncertain {
            step: step.clone(),
            task: task.clone(),
        });
        run.awaiting = Some(Waiting::Person);
        run.inflight = Some(Inflight {
            step,
            call_id: None,
        });
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::WaitingForPerson,
            effects: Vec::new(),
            rationale: format!("task `{task}` is uncertain: a person decides"),
        }
    }

    /// A person's decision `{task, decision, by}` on the uncertain task the
    /// run waits at. One for another task, or while the run does not wait
    /// on one, changes nothing.
    pub(super) fn on_resolve(
        &mut self,
        payload: &Value,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let mut run = self.run_state(ctx);
        if let Some(reaction) = self.resolve_blocked(&mut run, payload, ctx) {
            return reaction;
        }
        let Some(step) = run
            .inflight
            .as_ref()
            .filter(|_| run.awaiting == Some(Waiting::Person))
            .map(|inflight| inflight.step.clone())
        else {
            return Reaction::Ignored;
        };
        let Some(task) = self.uncertain_task(&run, &step) else {
            return Reaction::Ignored;
        };
        if payload.get("task").and_then(Value::as_str) != Some(task.as_str()) {
            return Reaction::Ignored;
        }
        let Some(decision) = payload
            .get("decision")
            .and_then(|d| serde_json::from_value::<Resolution>(d.clone()).ok())
        else {
            return Reaction::Ignored;
        };
        let plan = self.run.plan();
        let next = match decision {
            Resolution::Redo => plan.task_entry(&task),
            Resolution::Done | Resolution::Skip => plan.task_exit(&task),
        };
        let Some(next) = next.map(str::to_string) else {
            return Reaction::Ignored;
        };
        if decision == Resolution::Redo {
            // The step budget bounds one walk through the plan; the attempt
            // the person replaces does not count against the one they ask for.
            let spent = interrupted_attempt_steps(plan, &run, &task);
            run.counts.steps = run.counts.steps.saturating_sub(spent);
        }
        let by = payload
            .get("by")
            .and_then(Value::as_str)
            .map(str::to_string);
        run.uncertain.remove(&task);
        run.trace.push(TraceRecord::UncertainResolved {
            step,
            task,
            decision,
            by,
        });
        run.awaiting = None;
        run.inflight = None;
        self.walk_to(&mut run, &next, ctx)
    }
}

/// The payload of the [`RESOLVE_SIGNAL`] that carries a person's decision on
/// the uncertain task `task`.
#[must_use]
pub fn resolve_payload(task: &str, decision: Resolution, by: Option<&str>) -> Value {
    serde_json::json!({ "task": task, "decision": decision, "by": by })
}

/// How many steps of `task` started since the walk last entered it: the
/// attempt that was interrupted.
fn interrupted_attempt_steps(
    plan: &sven_harness_spec::HarnessPlan,
    run: &HarnessRunState,
    task: &str,
) -> u64 {
    let mut steps = 0;
    for record in run.trace.iter().rev() {
        if let TraceRecord::StepStarted { step, .. } = record {
            if plan.task_of(step) != Some(task) {
                break;
            }
            steps += 1;
        }
    }
    steps
}
