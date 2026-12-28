// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Lowering a validated workflow into the step specification ([`HarnessSpec`]).
//!
//! Each task becomes: an optional `when` branch, an `agent` step for its
//! work turn, an `agent` step (behind an optional branch) per follow-up
//! turn, then its checks with their repair attempts (see [`crate::lower_checks`]).
//! The tasks are chained in order, the success condition follows the last
//! one, and `complete` returns the declared outputs. Step ids are
//! `<task>__<role>...`; the source map records what each one is for.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use serde_json::{json, Value};

use crate::error::HarnessError;
use crate::lower_checks::{
    lower_checks, Builder, Kind, Phase, RepairPlan, Resolved, DEFAULT_REPAIR_PROMPT,
};
use crate::lower_context::{Context, LoopVars};
use crate::lower_corrections::{lower_corrections, Turn};
use crate::lower_system;

use crate::rewrite::{
    output_fact, pool_fact, rewrite_condition, rewrite_text, rewrite_value, stop_fact, Scope,
};
use crate::scratchpad;
use crate::source_map::{Lowering, SourceRef};
use crate::steps::{
    AgentStepSpec, AssignStepSpec, BranchStepSpec, CapabilityName, FailStepSpec, ForEachSpec,
    HarnessSpec, InputValue, IterateStepSpec, LimitsSpec, PredictStepSpec, ReturnStepSpec,
    StepContext, StepSpec, UntilSpec, API_VERSION, DEFAULT_MAX_ITEMS,
};
use crate::workflow::{decoding_of, GateDef, OnFailure, TaskSpec, WorkflowSpec};
use crate::workflow_capabilities::needed as needed_capabilities;

/// The id of the step the run returns from.
const COMPLETE: &str = "complete";

pub(super) fn origin(task: Option<&str>, role: &str) -> SourceRef {
    SourceRef {
        task: task.map(str::to_string),
        role: role.to_string(),
        check: None,
        attempt: None,
    }
}

/// The id of the task's loop step.
pub(super) fn iter_id(task: &TaskSpec) -> String {
    format!("{}__iter", task.name)
}

/// The first step that runs for a task.
pub(super) fn entry_of(task: &TaskSpec) -> String {
    if task.when.is_some() {
        format!("{}__when", task.name)
    } else if task.for_each.is_some() || task.until.is_some() {
        iter_id(task)
    } else {
        format!("{}__work", task.name)
    }
}

/// The fact an iteration's summary is stored under.
fn summary_fact(task: &TaskSpec) -> String {
    format!("work_{}", task.name)
}

/// Lowers a task's loop step, if it has a loop, whose body starts at `work`.
pub(super) fn lower_loop(
    b: &mut Builder,
    task: &TaskSpec,
    work: &str,
    next: &str,
    covers: Vec<String>,
) -> Result<(), HarnessError> {
    let id = iter_id(task);
    let at = origin(Some(&task.name), "loop");
    if let Some(each) = &task.for_each {
        b.add(
            &id,
            StepSpec::Iterate(Box::new(IterateStepSpec {
                for_each: Some(ForEachSpec {
                    source: each.source.clone(),
                    id: each.id.clone(),
                    max_items: each.max_items.unwrap_or(DEFAULT_MAX_ITEMS),
                    reconcile: each.reconcile,
                    covers,
                }),
                until: None,
                body: work.to_string(),
                then: next.to_string(),
                on_exhausted: None,
                store_as: Some(summary_fact(task)),
            })),
            at.clone(),
        );
    }
    if let Some(until) = &task.until {
        let exhausted = format!("{}__exhausted", task.name);
        b.add(
            &id,
            StepSpec::Iterate(Box::new(IterateStepSpec {
                for_each: None,
                until: Some(UntilSpec {
                    max_iterations: until.max_iterations,
                    max_iterations_input: None,
                }),
                body: work.to_string(),
                then: next.to_string(),
                on_exhausted: Some(exhausted.clone()),
                store_as: None,
            })),
            at.clone(),
        );
        b.add(
            &exhausted,
            StepSpec::Fail(Box::new(FailStepSpec {
                code: Some("until_exhausted".to_string()),
                message: Some(format!(
                    "task `{}`: {} did not reach {} {} within {} pass(es)",
                    task.name,
                    until.metric,
                    until.threshold.cmp.as_str(),
                    until.threshold.value,
                    until.max_iterations
                )),
            })),
            SourceRef {
                role: "failure".to_string(),
                ..at
            },
        );
    }
    Ok(())
}

/// Lowers one task, whose last step continues at `next`.
pub(super) fn lower_task(
    cx: &Context<'_>,
    b: &mut Builder,
    task: &TaskSpec,
    next: &str,
) -> Result<(), HarnessError> {
    let w = cx.w;
    let before = cx.before(&task.name);
    let through = cx.through(&task.name);
    let place = format!("task `{}`", task.name);
    let vars = cx.vars(task);
    let tools = crate::workflow_vars::tools_for(
        w,
        task,
        task.tools.clone().or_else(|| w.agent.tools.clone()),
    );
    let grants = crate::workflow_vars::grants(task);
    let decoding = decoding_of(&w.agent.sampling, &w.agent.thinking, &w.agent.turn)
        .overlaid_by(&decoding_of(&task.sampling, &task.thinking, &task.turn));
    let fact = output_fact(&task.name);
    let role = task.model.clone().or_else(|| w.agent.model.clone());
    let agent_system = lower_system::template(cx, vars)?;
    let task_system = task
        .system
        .as_deref()
        .map(|text| rewrite_text(text, &cx.scope(format!("{place}: system"), before, vars)))
        .transpose()?;
    if let Some(offered) = crate::lower_imports::offered(w, task) {
        return crate::lower_imports::lower_use(cx, b, task, &offered.name, next);
    }
    let publish_id = crate::lower_publish::lower(cx, b, task, through, vars, next)?;
    let (after_task, next) = (next, publish_id.as_deref().unwrap_or(next));
    let looping = task.for_each.is_some() || task.until.is_some();
    let conversation = crate::lower_body::conversation(cx, task, vars, before)?;
    let item_failure = crate::lower_body::item_failure_entry(w, task);

    // What the body hands over to when it is done: the loop step, which
    // decides whether another pass or item follows, or the next task.
    let after_body = if looping {
        iter_id(task)
    } else {
        next.to_string()
    };
    // An `until` task checks its metric after the body; a pass leaves the
    // loop, a miss returns to the loop step, which counts it.
    let after_checks = match &task.until {
        Some(until) => {
            let metric = cx.metric(&until.metric, until.threshold, vars, through)?;
            let phase = Phase {
                prefix: format!("{}__until", task.name),
                task: Some(task.name.clone()),
                fail_code: "until_failed",
                what: place.clone(),
                place: format!("{place}: until"),
                repair: None,
                loop_back: Some(iter_id(task)),
                item_failure: None,
            };
            lower_checks(b, &phase, &[metric], next)?
        }
        None => after_body.clone(),
    };

    let what = if vars.item {
        format!("{place} item `{{{{ facts.item_id }}}}`")
    } else {
        place.clone()
    };
    let mut checks = cx.task_checks(task, through)?;
    if let Some(command) = &task.command {
        // The task's work: the command runs first, before any check, and its
        // typed result is the task's output.
        let mut run = cx.command_run(&task.name, command, vars, before)?;
        run.store_as = fact.clone();
        checks.insert(
            0,
            Resolved {
                label: "command".to_string(),
                kind: Kind::Command(run),
                required: true,
            },
        );
    }
    let repair_count = task
        .repair
        .as_ref()
        .map(|r| {
            crate::lower_counts::parse(
                &r.attempts,
                r.at_most,
                &(1..=crate::lower_counts::MAX_REPAIR_ATTEMPTS),
                w.inputs.as_ref(),
                &place,
            )
        })
        .transpose()?;
    let answer_repairs = repair_count
        .as_ref()
        .map(|count| u32::try_from(count.unroll).unwrap_or(u32::MAX));
    let answer_repairs_input = repair_count.as_ref().and_then(|count| count.input.clone());
    let repair_allowance = task
        .repair
        .as_ref()
        .and_then(|r| r.allowance.as_ref())
        .map(|v| match v {
            Value::String(text) => {
                rewrite_text(text, &cx.scope(format!("{place}: repair"), through, vars))
            }
            other => Ok(other.to_string()),
        })
        .transpose()?;
    let repair = task
        .repair
        .as_ref()
        .zip(repair_count)
        .map(|(r, count)| RepairPlan {
            attempts: u32::try_from(count.unroll).unwrap_or(u32::MAX),
            limit_input: count.input,
            prompt: r
                .prompt
                .clone()
                .unwrap_or_else(|| DEFAULT_REPAIR_PROMPT.to_string()),
            tools: tools.clone(),
            fact: fact.clone(),
            inputs: cx.inputs.as_ref(),
            tasks: through,
            item: vars.item,
            iteration: vars.iteration,
            decoding: decoding.clone(),
            model_only: task
                .model_only
                .then(|| task.schema.is_some().then(|| task.name.clone())),
            role: role.clone(),
            stop: (!task.model_only).then(|| stop_fact(&task.name)),
            pool: (!task.model_only).then(|| pool_fact(&task.name)),
            max_repeated_results: task.max_repeated_results,
            allowance: repair_allowance.clone(),
            conversation: Some(conversation.clone()),
            system: if task.model_only {
                task_system.clone()
            } else {
                agent_system.clone()
            },
            structured: &cx.structured,
            gates: &cx.command_gates,
            vars: grants.clone(),
            var_names: &cx.var_names,
        });
    let has_checks = !checks.is_empty();
    let phase = Phase {
        prefix: task.name.clone(),
        task: Some(task.name.clone()),
        fail_code: "gate_failed",
        what,
        place: place.clone(),
        repair,
        loop_back: None,
        item_failure: item_failure.clone(),
    };
    // The corrections come after the task's own checks and before the loop or
    // the next task.
    let after_checks = match &task.corrections {
        Some(c) => {
            let mut visible: Vec<String> = through.to_vec();
            visible.extend(cx.authors.iter().cloned());
            lower_corrections(
                b,
                c,
                &Turn {
                    cx,
                    task,
                    vars,
                    visible: &visible,
                    tools: tools.clone(),
                    agent_system: agent_system.clone(),
                    conversation: conversation.clone(),
                    grants: grants.clone(),
                    role: role.clone(),
                    decoding: decoding.clone(),
                    stop: stop_fact(&task.name),
                    pool: pool_fact(&task.name),
                    exit: &after_checks,
                },
            )?
        }
        None => after_checks,
    };
    let mut following = lower_checks(b, &phase, &checks, &after_checks)?;
    // A required variable is checked after the task's turns, before its checks.
    following = crate::workflow_vars::lower_required(
        w,
        b,
        task,
        &crate::workflow_vars::Reminder {
            tools: tools.clone(),
            conversation: conversation.clone(),
            system: agent_system.clone(),
            role: role.clone(),
            decoding: decoding.clone(),
            stop: stop_fact(&task.name),
            pool: pool_fact(&task.name),
            max_repeated_results: task.max_repeated_results,
            context: w.context_of(task),
        },
        item_failure.as_deref(),
        following,
    );

    let stop = stop_fact(&task.name);
    let pool = pool_fact(&task.name);
    let allowance =
        |value: &Option<Value>, scope: &Scope<'_>| -> Result<Option<String>, HarnessError> {
            value
                .as_ref()
                .map(|v| match v {
                    Value::String(text) => rewrite_text(text, scope),
                    other => Ok(other.to_string()),
                })
                .transpose()
        };
    for (j, turn) in task.follow_ups.iter().enumerate().rev() {
        let scope = cx.scope(format!("{place}: follow_ups[{j}]"), through, vars);
        let count = match &turn.max {
            Some(max) => crate::lower_counts::parse(
                max,
                turn.at_most,
                &(1..=8),
                w.inputs.as_ref(),
                &format!("{place}: follow_ups[{j}]"),
            )?,
            None => crate::lower_counts::Count {
                unroll: 1,
                input: None,
            },
        };
        let times = count.unroll;
        let after = following.clone();
        // The turn is sent up to `max` times, each only while its condition
        // holds; the condition is read again after every turn. With a `max`
        // read from an input, a send past what the input allows is skipped.
        for k in (0..times).rev() {
            let id = if k == 0 {
                format!("{}__f{j}", task.name)
            } else {
                format!("{}__f{j}_{k}", task.name)
            };
            b.add(
                &id,
                StepSpec::Agent(Box::new(AgentStepSpec {
                    prompt: rewrite_text(&turn.task, &scope)?,
                    tools: tools.clone(),
                    store_as: Some(fact.clone()),
                    conversation: Some(conversation.clone()),
                    vars: grants.clone(),
                    system: agent_system.clone(),
                    origin: Some("follow_up".to_string()),
                    role: role.clone(),
                    stop_as: Some(stop.clone()),
                    pool: Some(pool.clone()),
                    allowance: if k == 0 {
                        allowance(&turn.allowance, &scope)?
                    } else {
                        None
                    },
                    max_repeated_results: task.max_repeated_results,
                    decoding: decoding.clone(),
                    attach: Vec::new(),
                    goal: None,
                    context: None,
                    verdict: None,
                    then: following.clone(),
                })),
                origin(Some(&task.name), "follow_up"),
            );
            following = match &turn.when {
                None => id,
                Some(condition) => {
                    let when_id = format!("{id}_when");
                    b.add(
                        &when_id,
                        StepSpec::Branch(Box::new(BranchStepSpec {
                            on: rewrite_condition(condition, &scope, &task.name)?,
                            when_true: id,
                            when_false: following,
                        })),
                        origin(Some(&task.name), "follow_up"),
                    );
                    when_id
                }
            };
            if let Some(name) = &count.input {
                let cap = format!("{}__f{j}_{k}_cap", task.name);
                b.add(
                    &cap,
                    StepSpec::Branch(Box::new(BranchStepSpec {
                        on: crate::lower_counts::at_least(name, k + 1),
                        when_true: following,
                        when_false: after.clone(),
                    })),
                    origin(Some(&task.name), "follow_up"),
                );
                following = cap;
            }
        }
    }

    let scope = cx.scope(format!("{place}: task"), before, vars);
    let task_prompt = rewrite_text(&task.task, &scope)?;
    let prompt = match &w.agent.instructions {
        Some(text) => {
            let instructions =
                rewrite_text(text, &cx.scope("agent.instructions".into(), &[], vars))?;
            format!("{}\n\n{task_prompt}", instructions.trim_end())
        }
        None => task_prompt.clone(),
    };
    let work = format!("{}__work", task.name);
    // A message step of the conversation with no checks and no goal is decided
    // by the model's verdict, given against what is true when it is done
    // (SL-SPEC-014 STP-5, DON-6).
    let verdict = match (&task.done, w.context_of(task).is_conversation()) {
        (_, false) => None,
        (Some(done), true) => Some(rewrite_text(done, &scope)?),
        (None, true) => Some(task_prompt.clone()),
    };
    let goal = crate::task_goal::lower(
        cx,
        b,
        task,
        (vars, before),
        (&following, item_failure.as_deref()),
    )?;
    let work_step = if crate::lower_body::is_check_task(task) {
        // A check task has no turn: its work is to record an empty output and
        // go on to its checks.
        StepSpec::Assign(Box::new(AssignStepSpec {
            set: [(fact, json!(""))].into_iter().collect(),
            then: following,
        }))
    } else if task.model_only {
        StepSpec::Predict(Box::new(PredictStepSpec {
            prompt,
            schema: task.schema.is_some().then(|| task.name.clone()),
            store_as: Some(fact),
            conversation: Some(conversation),
            system: task_system.clone(),
            origin: Some("task".to_string()),
            role: role.clone(),
            decoding: decoding.clone(),
            repair_attempts: answer_repairs,
            repair_limit_input: answer_repairs_input,
            on_unusable_answer: item_failure.clone(),
            then: following,
        }))
    } else {
        StepSpec::Agent(Box::new(AgentStepSpec {
            prompt,
            tools,
            store_as: Some(fact),
            conversation: Some(conversation),
            vars: grants,
            system: agent_system.clone(),
            origin: Some("task".to_string()),
            role: role.clone(),
            stop_as: Some(stop),
            pool: Some(pool),
            allowance: allowance(&task.allowance, &scope)?,
            max_repeated_results: task.max_repeated_results,
            decoding: decoding.clone(),
            attach: task
                .attach
                .iter()
                .map(|path| rewrite_text(path, &scope))
                .collect::<Result<_, _>>()?,
            context: None,
            verdict: verdict.filter(|_| !has_checks && goal.is_none()),
            goal,
            then: following,
        }))
    };
    b.add(&work, work_step, origin(Some(&task.name), "work"));
    if looping {
        let covers = task
            .for_each
            .iter()
            .flat_map(|each| &each.covers)
            .map(|path| rewrite_text(path, &cx.scope(format!("{place}: covers"), before, vars)))
            .collect::<Result<Vec<_>, _>>()?;
        let body = crate::workflow_vars::lower_reset(w, b, task, &work);
        lower_loop(b, task, &body, next, covers)?;
        crate::lower_body::lower_item_failure(cx, b, task)?;
    }
    if let Some(condition) = &task.when {
        let scope = cx.scope(format!("{place}: when"), before, LoopVars::default());
        let entered = if looping { iter_id(task) } else { work };
        let skipped = skip_step(cx, b, task, after_task);
        b.add(
            &entry_of(task),
            StepSpec::Branch(Box::new(BranchStepSpec {
                on: rewrite_condition(condition, &scope, &task.name)?,
                when_true: entered,
                when_false: skipped,
            })),
            origin(Some(&task.name), "when"),
        );
    }
    Ok(())
}

/// What a task that was skipped (its `when` did not hold) leaves behind, so
/// that later templates read an empty output and the stop status `skipped`
/// instead of a hole: `""` for a text output, an object of empty strings for
/// the fields of a structured one.
pub(super) fn skip_step(cx: &Context<'_>, b: &mut Builder, task: &TaskSpec, next: &str) -> String {
    let fields: Option<Vec<String>> = match crate::lower_imports::offered(cx.w, task) {
        Some(offered) => Some(offered.outputs.keys().cloned().collect()),
        None => task
            .schema
            .as_ref()
            .and_then(|schema| schema.get("properties"))
            .and_then(Value::as_object)
            .map(|props| props.keys().cloned().collect()),
    };
    let output = match fields {
        Some(names) => Value::Object(names.into_iter().map(|n| (n, json!(""))).collect()),
        None => json!(""),
    };
    let id = format!("{}__skip", task.name);
    b.add(
        &id,
        StepSpec::Assign(Box::new(AssignStepSpec {
            set: [
                (output_fact(&task.name), output),
                (stop_fact(&task.name), json!("skipped")),
                (pool_fact(&task.name), json!(0)),
            ]
            .into_iter()
            .collect(),
            then: next.to_string(),
        })),
        origin(Some(&task.name), "skipped"),
    );
    id
}

fn lower_success(cx: &Context<'_>, b: &mut Builder) -> Result<String, HarnessError> {
    let w = cx.w;
    let none = LoopVars::default();
    let names = &cx.order;
    let mut checks = Vec::new();
    for gate in &w.success.gates {
        checks.push(cx.gate(gate, none, names)?);
    }
    for (reference, keys) in &w.success.metrics {
        let threshold = keys
            .threshold()
            .map_err(|e| HarnessError::Invalid(format!("success.metrics.{reference}: {e}")))?;
        checks.push(cx.metric(reference, threshold, none, names)?);
    }
    if let Some(items) = &w.success.work_items {
        // `unfinished` counts every item not completed, `pending` the ones
        // neither completed nor failed.
        let wanted = [
            (items.all_completed, "unfinished", "did not all complete"),
            (
                items.all_settled,
                "pending",
                "were not all worked (the loop never finished)",
            ),
        ];
        for (_, field, what) in wanted.into_iter().filter(|(on, ..)| *on) {
            for task in w.workflow.iter().filter(|t| t.for_each.is_some()) {
                checks.push(Resolved {
                    label: format!("work_items.{}", task.name),
                    required: true,
                    kind: Kind::Fact {
                        path: format!("facts.{}.{field}", summary_fact(task)),
                        equals: json!(0),
                        failure: format!("work items of task `{}` {what}", task.name),
                    },
                });
            }
        }
    }
    let phase = Phase {
        prefix: "success".to_string(),
        task: None,
        fail_code: "success_check_failed",
        what: "the success condition".to_string(),
        place: "success".to_string(),
        repair: None,
        loop_back: None,
        item_failure: None,
    };
    lower_checks(b, &phase, &checks, COMPLETE)
}

fn outputs_value(cx: &Context<'_>) -> Result<Value, HarnessError> {
    let w = cx.w;
    let Some(outputs) = &w.outputs else {
        return Ok(json!({ "status": "completed" }));
    };
    let mut value = serde_json::Map::new();
    for (name, decl) in outputs {
        let scope = cx.scope(format!("outputs.{name}"), &cx.order, LoopVars::default());
        value.insert(name.clone(), rewrite_value(&decl.value, &scope)?);
    }
    if w.on_failure == OnFailure::Return {
        value.insert("status".into(), json!("completed"));
    }
    Ok(Value::Object(value))
}

/// With `on_failure: return`, every step that would end the run as failed
/// returns the outputs instead, marked failed and naming the failure.
fn returning_failures(cx: &Context<'_>, b: &mut Builder) -> Result<(), HarnessError> {
    let outputs = outputs_value(cx)?;
    for step in b.steps.values_mut() {
        let StepSpec::Fail(fail) = step else { continue };
        let mut value = match &outputs {
            Value::Object(map) => map.clone(),
            _ => serde_json::Map::new(),
        };
        value.insert("status".into(), json!("failed"));
        value.insert(
            "failure".into(),
            json!({ "code": fail.code, "message": fail.message }),
        );
        *step = StepSpec::Return(Box::new(ReturnStepSpec {
            value: Value::Object(value),
        }));
    }
    Ok(())
}

/// Marks every message step of a task whose turns are taken in the
/// conversation (SL-SPEC-014 SCX-2). A step that asks a supervisor's author
/// (`corrections`) is a model-only agent of its own and is not marked.
fn mark_conversation_steps(w: &WorkflowSpec, b: &mut Builder) {
    let tasks: std::collections::BTreeMap<&str, &TaskSpec> = w
        .all_tasks()
        .into_iter()
        .map(|t| (t.name.as_str(), t))
        .collect();
    for (id, step) in &mut b.steps {
        let StepSpec::Agent(agent) = step else {
            continue;
        };
        let Some(task) = b
            .source
            .get(id)
            .and_then(|s| s.task.as_deref())
            .and_then(|name| tasks.get(name))
        else {
            continue;
        };
        if agent.origin.as_deref() != Some("correction") && w.context_of(task).is_conversation() {
            agent.context = Some(StepContext::Conversation);
        }
    }
}

/// Lowers `w`, which has passed [`crate::workflow_validate::validate`].
///
/// # Errors
///
/// A template that reads something the author may not: an undeclared input,
/// a task that has not run, an internal namespace.
pub(super) fn lower(w: &WorkflowSpec) -> Result<HarnessSpec, HarnessError> {
    let cx = Context {
        w,
        inputs: w.inputs.as_ref().map(|i| i.keys().cloned().collect()),
        authors: w
            .all_tasks()
            .into_iter()
            .filter_map(|t| t.corrections.as_ref().map(|c| c.author.name.clone()))
            .collect(),
        command_gates: w
            .gates
            .iter()
            .filter(|(_, g)| matches!(g, GateDef::Command(_) | GateDef::Person(_)))
            .map(|(name, _)| name.clone())
            .collect(),
        structured: w
            .all_tasks()
            .into_iter()
            .filter(|t| t.schema.is_some() || t.command.is_some())
            .map(|t| t.name.clone())
            .collect(),
        imported: w
            .all_tasks()
            .into_iter()
            .filter_map(|t| {
                let offered = w.resolved.get(t.use_import.as_deref()?)?;
                Some((t.name.clone(), offered.outputs.keys().cloned().collect()))
            })
            .collect(),
        order: w.runnable().into_iter().map(|t| t.name.clone()).collect(),
        var_names: w.variables.keys().cloned().collect(),
    };
    let mut b = Builder::default();
    let mut next = lower_success(&cx, &mut b)?;
    b.add(
        COMPLETE,
        StepSpec::Return(Box::new(ReturnStepSpec {
            value: outputs_value(&cx)?,
        })),
        origin(None, "complete"),
    );
    // Every task is lowered, so one task's mistakes do not hide another's.
    let mut lowered = Vec::new();
    for task in w.workflow.iter().rev() {
        lowered.push(if task.body.is_empty() {
            lower_task(&cx, &mut b, task, &next)
        } else {
            crate::lower_body::lower_group(&cx, &mut b, task, &next)
        });
        next = entry_of(task);
    }
    lowered.reverse();
    HarnessError::gather(lowered)?;
    next = lower_system::lower_variants(&cx, &mut b, next)?;

    if w.on_failure == OnFailure::Return {
        returning_failures(&cx, &mut b)?;
    }
    mark_conversation_steps(w, &mut b);
    let limits = w.execution.limits.clone().unwrap_or_default();
    // A plan without loops is acyclic, so no run executes a step twice: the
    // step count is the exact bound. With loops it is the bound above. Either
    // way the author's tighter `steps` wins.
    let max_steps = limits
        .steps
        .unwrap_or_else(|| crate::lower_counts::step_bound(w, &b.steps));
    let capabilities = match &w.capabilities {
        Some(declared) => declared.clone(),
        None => needed_capabilities(w)
            .into_iter()
            .map(CapabilityName)
            .collect(),
    };
    Ok(HarnessSpec {
        api_version: API_VERSION.to_string(),
        name: w.name.clone(),
        description: w.description.clone(),
        inputs: w.inputs.clone(),
        outputs: w.outputs.as_ref().map(|outputs| {
            outputs
                .iter()
                .map(|(name, decl)| {
                    (
                        name.clone(),
                        InputValue {
                            description: decl.description.clone(),
                            schema: decl.schema.clone(),
                            ..InputValue::of(decl.ty.clone())
                        },
                    )
                })
                .collect()
        }),
        capabilities: Some(capabilities),
        limits: Some(LimitsSpec {
            max_steps: Some(max_steps),
            max_model_turns: limits.model_turns,
            max_tool_calls: limits.tool_calls.as_ref().and_then(Value::as_u64),
            max_tool_calls_input: limits
                .tool_calls
                .as_ref()
                .and_then(Value::as_str)
                .and_then(|text| crate::expr::Template::parse(text).ok())
                .and_then(|t| t.single_hole().map(|h| h.segments()[1..].join("."))),
            max_delegate_depth: limits.delegate_depth,
            max_cost_microusd: limits.cost_microusd(),
        }),
        entry: next,
        steps: b.steps,
        variables: crate::workflow_vars::decls(w),
        schemas: {
            // Every task, a loop body's too: a structured answer may be
            // asked for per item.
            let schemas: std::collections::BTreeMap<String, Value> = w
                .all_tasks()
                .into_iter()
                .filter_map(|t| t.schema.clone().map(|s| (t.name.clone(), s)))
                .collect();
            (!schemas.is_empty()).then_some(schemas)
        },
        lowering: Some(Lowering {
            profile: w.agent.profile.as_str().to_string(),
            scratchpad: scratchpad::lower(&cx)?,
            source_map: b.source,
            no_retry: w
                .all_tasks()
                .into_iter()
                .filter(|t| t.has_external_effect())
                .map(|t| t.name.clone())
                .collect(),
            task_digests: std::collections::BTreeMap::new(),
            conversation: w.takes_conversation_turns(),
        }),
    })
}
