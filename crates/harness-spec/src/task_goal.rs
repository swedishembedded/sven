// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A task's goal: what the document says, what it is checked against, and
//! what the task's agent step carries.
//!
//! `goal: <objective>` or `goal: {objective, check, max_turns}` on an agent
//! task gives the task's agent a standing goal. The goal policy that drives
//! an interactive goal drives it at run time: after each turn the check (a
//! named command gate, run by the gate tool) is run and the agent is prompted
//! again until the goal is met, or it gives up. Lowering adds two steps: the
//! check's gate step, which only the agent step runs (its own edges are never
//! followed), and the step a goal that was given up continues at, which ends
//! the task's attempt as failed. A loop (the workflow itself) has no goal.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use crate::error::HarnessError;
use crate::lower_checks::{gate_step, Builder};
use crate::lower_context::{Context, LoopVars};
use crate::rewrite::rewrite_text;
use crate::source_map::SourceRef;
use crate::steps::{FailStepSpec, StepGoal, StepSpec};
use crate::workflow::{GateDef, TaskSpec, WorkflowSpec};
use crate::workflow_goal::MAX_GOAL_TURNS;

/// Checks a task's goal: on an agent task only, a non-empty objective, a
/// turn budget within bounds, a check that names a command gate.
pub(super) fn validate(w: &WorkflowSpec, task: &TaskSpec, place: &str) -> Result<(), HarnessError> {
    let Some(goal) = &task.goal else {
        return Ok(());
    };
    let invalid = |why: String| Err(HarnessError::Invalid(format!("{place}: goal: {why}")));
    let agent = !task.model_only
        && task.command.is_none()
        && task.use_import.is_none()
        && task.body.is_empty()
        && !task.task.trim().is_empty();
    if !agent {
        return invalid(
            "a goal belongs to the agent of a task with a prompt, not to a model-only, command, \
             `use`, check or loop task"
                .into(),
        );
    }
    if goal.objective.trim().is_empty() {
        return invalid("the objective is empty".into());
    }
    if goal.max_turns.is_some_and(|n| n == 0 || n > MAX_GOAL_TURNS) {
        return invalid(format!("max_turns must be within 1..={MAX_GOAL_TURNS}"));
    }
    match goal.check.as_deref().map(|name| (name, w.gates.get(name))) {
        None | Some((_, Some(GateDef::Command(_)))) => Ok(()),
        Some((name, Some(_))) => invalid(format!("check `{name}` must be a command gate")),
        Some((name, None)) => invalid(format!(
            "check `{name}` is not a declared gate (declared: {})",
            w.gates.keys().cloned().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// The fact a task's goal is kept in once it ended unmet.
fn goal_fact(task: &TaskSpec) -> String {
    format!("goal_{}", task.name)
}

/// Lowers `task`'s goal: its check's gate step and the step a goal that was
/// given up continues at (`item_failure` inside a loop that survives a failed
/// item, else the run's failure); `None` without a goal.
pub(super) fn lower(
    cx: &Context<'_>,
    b: &mut Builder,
    task: &TaskSpec,
    (vars, tasks): (LoopVars, &[String]),
    (next, item_failure): (&str, Option<&str>),
) -> Result<Option<StepGoal>, HarnessError> {
    let Some(goal) = &task.goal else {
        return Ok(None);
    };
    let origin = |role: &str, check: Option<&String>| SourceRef {
        task: Some(task.name.clone()),
        role: role.to_string(),
        check: check.cloned(),
        attempt: check.map(|_| 0),
    };
    let check = match (&goal.check, goal.check.as_ref().map(|n| cx.w.gates.get(n))) {
        (Some(name), Some(Some(GateDef::Command(gate)))) => {
            let run = cx.command_run(name, gate, vars, tasks)?;
            let id = format!("{}__goal_check", task.name);
            b.add(
                &id,
                gate_step(&run, next, next),
                origin("check", Some(name)),
            );
            Some(id)
        }
        _ => None,
    };
    let fact = goal_fact(task);
    let message = format!(
        "task `{}`: the agent gave up on its goal: {{{{ facts.{fact}.reason }}}}",
        task.name
    );
    let given_up = format!("{}__goal_given_up", task.name);
    let step = match item_failure {
        Some(target) => crate::lower_checks::fail_item(&message, target),
        None => StepSpec::Fail(Box::new(FailStepSpec {
            code: Some("goal_given_up".to_string()),
            message: Some(message),
        })),
    };
    b.add(&given_up, step, origin("failure", None));
    let scope = cx.scope(format!("task `{}`: goal", task.name), tasks, vars);
    Ok(Some(StepGoal {
        objective: rewrite_text(&goal.objective, &scope)?,
        max_turns: goal.max_turns,
        check,
        fact,
        on_given_up: given_up,
    }))
}
