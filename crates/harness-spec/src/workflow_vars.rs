// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Run variables in the workflow language: what a document may declare and
//! grant, and what lowering emits for them.
//!
//! `variables:` declares typed values; a task's `vars:` names the ones it may
//! see (`read`), set (`write`) or must set (`required`). An agent task that
//! names any is offered the harness's variable tools, answered by the machine.
//! A `required` variable still unset when the task's turns end earns the agent
//! a reminder in its own conversation (twice at most); still unset, the run
//! fails with `missing_variable`. An `item` variable is cleared when each loop
//! item or pass begins.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::BTreeMap;

use serde_json::json;

use crate::lower::origin;
use crate::lower_checks::Builder;

use crate::error::HarnessError;
use crate::steps::{
    AgentStepSpec, AssignStepSpec, BranchStepSpec, FailStepSpec, IOType, StepContext, StepDecoding,
    StepSpec,
};
use crate::steps_validate::is_identifier;
use crate::vars::{var_fact, var_set_fact, VarAccess, VarScope, VarUse, VariableDecl, VAR_TOOLS};
use crate::workflow::{TaskSpec, WorkflowSpec};

/// How many times an agent is reminded of one required variable.
const REMINDERS: u32 = 2;

fn invalid(message: String) -> HarnessError {
    HarnessError::Invalid(message)
}

/// Checks the declarations and every task's grants.
pub(super) fn validate(w: &WorkflowSpec) -> Result<(), HarnessError> {
    for (name, decl) in &w.variables {
        if !is_identifier(name) || name.contains('-') {
            return Err(invalid(format!(
                "variables.{name}: a variable name is lowercase letters, digits and `_`, \
                 starting with a letter"
            )));
        }
        if let Some(schema) = &decl.schema {
            if decl.ty != IOType::Json || !schema.is_object() {
                return Err(invalid(format!(
                    "variables.{name}: `schema` is an object, for a `json` variable"
                )));
            }
        }
    }
    let lists = std::iter::once(("agent.tools".to_string(), w.agent.tools.as_ref())).chain(
        w.all_tasks()
            .into_iter()
            .map(|t| (format!("task `{}`: tools", t.name), t.tools.as_ref())),
    );
    for (place, list) in lists {
        if let Some(tool) = list
            .into_iter()
            .flatten()
            .find(|t| VAR_TOOLS.contains(&t.as_str()))
        {
            return Err(invalid(format!(
                "{place}: `{tool}` is offered automatically to a task that names variables \
                 (`vars:`); do not list it"
            )));
        }
    }
    for task in w.all_tasks() {
        let place = format!("task `{}`", task.name);
        for (name, use_) in &task.vars {
            if !w.variables.contains_key(name) {
                return Err(invalid(format!(
                    "{place}: vars names `{name}`, which is not declared under `variables`"
                )));
            }
            let agent = !task.model_only
                && !crate::lower_body::is_check_task(task)
                && task.use_import.is_none()
                && task.body.is_empty();
            if *use_ != VarUse::Read && !agent {
                return Err(invalid(format!(
                    "{place}: only an agent task can set a variable; `{name}` can be `read` \
                     here (a gate's `capture` sets one without a model)"
                )));
            }
        }
        if !task.body.is_empty() && !task.vars.is_empty() {
            return Err(invalid(format!(
                "{place}: `vars` belongs to the tasks of the `do` body"
            )));
        }
        let agent_task = !task.model_only && !crate::lower_body::is_check_task(task);
        // A task whose turns are taken in the conversation fills a field with
        // the loop's own call, not with the variable tools (FLD-3).
        let needs_tools = !w.context_of(task).is_conversation();
        if needs_tools
            && agent_task
            && !task.vars.is_empty()
            && task.tools.is_none()
            && w.agent.tools.is_none()
        {
            return Err(invalid(format!(
                "{place}: a task that names variables needs a `tools` list (on the task or the \
                 agent); the variable tools are added to it"
            )));
        }
    }
    Ok(())
}

/// A gate's `capture` names a declared variable, and no gate reads a variable
/// that an agent can set after a task the gate checks: a check never runs
/// code, or judges data, that a later agent controls.
pub(super) fn validate_gates(w: &WorkflowSpec) -> Result<(), HarnessError> {
    use crate::workflow::{Check, GateDef};
    for (name, gate) in &w.gates {
        if let GateDef::Command(c) = gate {
            if let Some(var) = &c.capture {
                if !w.variables.contains_key(var) {
                    return Err(invalid(format!(
                        "gates.{name}: capture names `{var}`, which is not declared under \
                         `variables`"
                    )));
                }
            }
        }
    }
    let order = w.runnable();
    let position = |task: &str| order.iter().position(|t| t.name == task);
    // Where each gate is used: the position of the task it checks.
    let mut uses: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
    for (at, task) in order.iter().enumerate() {
        for check in &task.verify {
            if let Check::Gate(g) | Check::Soft(g) = check {
                uses.entry(g).or_default().push((at, &task.name));
            }
        }
        if let Some(c) = &task.corrections {
            uses.entry(&c.check).or_default().push((at, &task.name));
            uses.entry(&c.accept).or_default().push((at, &task.name));
        }
    }
    for owner in &w.workflow {
        let failure = owner
            .for_each
            .as_ref()
            .and_then(|e| e.on_item_failure.as_ref());
        let last = owner
            .body
            .last()
            .map_or(owner.name.as_str(), |t| t.name.as_str());
        if let (Some(failure), Some(at)) = (failure, position(last)) {
            for g in &failure.verify {
                uses.entry(g).or_default().push((at, &owner.name));
            }
        }
    }
    for (gate, used) in &uses {
        let Some(GateDef::Command(c)) = w.gates.get(*gate) else {
            continue;
        };
        for var in read_vars(c) {
            for (at, writer) in order.iter().enumerate() {
                let writes = matches!(
                    writer.vars.get(&var),
                    Some(VarUse::Write | VarUse::Required)
                );
                if let Some((_, checked)) = used.iter().find(|(u, _)| writes && at > *u) {
                    return Err(invalid(format!(
                        "gate `{gate}` reads variable `{var}`, which task `{}` can set after task \
                         `{checked}` is checked by the gate: a check must not run code or judge \
                         data that a later agent controls (make `{var}` read-only there, or set \
                         it earlier)",
                        writer.name
                    )));
                }
            }
        }
    }
    Ok(())
}

/// The variables a command gate's command, script, environment or standard
/// input reads.
fn read_vars(gate: &crate::workflow::CommandGate) -> Vec<String> {
    let mut texts: Vec<&str> = gate.env.values().map(String::as_str).collect();
    texts.extend(gate.command.iter().flatten().map(String::as_str));
    texts.extend(gate.stdin.as_deref());
    let steps = gate.commands();
    let scripts: Vec<String> = steps.into_iter().flat_map(|s| s.argv).collect();
    texts.extend(scripts.iter().map(String::as_str));
    let mut found = Vec::new();
    for text in texts {
        let Ok(template) = crate::expr::Template::parse(text) else {
            continue;
        };
        for path in template.paths() {
            if path.root() == "vars" {
                if let Some(name) = path.segments().get(1) {
                    if !found.contains(name) {
                        found.push(name.clone());
                    }
                }
            }
        }
    }
    found
}

/// The declarations as the plan carries them.
pub(super) fn decls(w: &WorkflowSpec) -> BTreeMap<String, VariableDecl> {
    w.variables
        .iter()
        .map(|(name, v)| {
            (
                name.clone(),
                VariableDecl {
                    ty: v.ty.clone(),
                    schema: v.schema.clone(),
                    description: v.description.clone(),
                },
            )
        })
        .collect()
}

/// What the task's agent steps may do with each variable it names.
pub(super) fn grants(task: &TaskSpec) -> BTreeMap<String, VarAccess> {
    task.vars
        .iter()
        .map(|(name, use_)| {
            let access = match use_ {
                VarUse::Read => VarAccess::Read,
                VarUse::Write | VarUse::Required => VarAccess::Write,
            };
            (name.clone(), access)
        })
        .collect()
}

/// The task's tool list with the variable tools added when it names any.
pub(super) fn tools_for(
    w: &WorkflowSpec,
    task: &TaskSpec,
    tools: Option<Vec<String>>,
) -> Option<Vec<String>> {
    if task.vars.is_empty() || w.context_of(task).is_conversation() {
        return tools;
    }
    let mut tools = tools.unwrap_or_default();
    tools.extend(VAR_TOOLS.iter().map(|t| (*t).to_string()));
    Some(tools)
}

/// What a reminder turn is sent with: the task's own turn settings.
pub(super) struct Reminder {
    pub tools: Option<Vec<String>>,
    pub conversation: String,
    pub system: Option<String>,
    pub role: Option<String>,
    pub decoding: StepDecoding,
    pub stop: String,
    pub pool: String,
    pub max_repeated_results: Option<u32>,
    /// Where the reminder is taken. In the conversation it is one fill turn
    /// (SL-SPEC-014 FLD-6), not two reminders.
    pub context: StepContext,
}

/// Lowers the checks of the task's required variables, which run after its
/// turns and before its checks; returns the first step (`next` when the task
/// requires nothing).
pub(super) fn lower_required(
    w: &WorkflowSpec,
    b: &mut Builder,
    task: &TaskSpec,
    turn: &Reminder,
    item_failure: Option<&str>,
    next: String,
) -> String {
    let mut following = next;
    let required: Vec<&String> = task
        .vars
        .iter()
        .filter(|(_, use_)| **use_ == VarUse::Required)
        .map(|(name, _)| name)
        .collect();
    for name in required.into_iter().rev() {
        let decl = &w.variables[name];
        let at = origin(Some(&task.name), "variables");
        let fail = format!("{}__var_{name}_fail", task.name);
        let reminders = if turn.context.is_conversation() {
            1
        } else {
            REMINDERS
        };
        let message = format!(
            "task `{}`: the required variable `{name}` was not set (the agent was reminded \
             {reminders} times)",
            task.name
        );
        let step = match item_failure {
            Some(target) => crate::lower_checks::fail_item(&message, target),
            None => StepSpec::Fail(Box::new(FailStepSpec {
                code: Some("missing_variable".to_string()),
                message: Some(message),
            })),
        };
        b.add(&fail, step, at.clone());
        let mut on_missing = fail;
        for k in (1..=reminders).rev() {
            let check = format!("{}__var_{name}_c{k}", task.name);
            b.add(
                &check,
                StepSpec::Branch(Box::new(BranchStepSpec {
                    on: json!(format!("facts.{}", var_set_fact(name))),
                    when_true: following.clone(),
                    when_false: on_missing,
                })),
                at.clone(),
            );
            let remind = format!("{}__var_{name}_r{k}", task.name);
            b.add(
                &remind,
                StepSpec::Agent(Box::new(AgentStepSpec {
                    prompt: if turn.context.is_conversation() {
                        fill_text(name, &decl.ty, decl.description.as_deref())
                    } else {
                        reminder_text(name, &decl.ty, decl.description.as_deref())
                    },
                    tools: turn.tools.clone(),
                    store_as: None,
                    conversation: Some(turn.conversation.clone()),
                    vars: grants(task),
                    system: turn.system.clone(),
                    origin: Some(
                        if turn.context.is_conversation() {
                            "fill"
                        } else {
                            "variables"
                        }
                        .to_string(),
                    ),
                    role: turn.role.clone(),
                    stop_as: Some(turn.stop.clone()),
                    pool: Some(turn.pool.clone()),
                    allowance: None,
                    max_repeated_results: turn.max_repeated_results,
                    decoding: turn.decoding.clone(),
                    attach: Vec::new(),
                    goal: None,
                    context: None,
                    verdict: None,
                    then: check,
                })),
                at.clone(),
            );
            on_missing = remind;
        }
        let entry = format!("{}__var_{name}", task.name);
        b.add(
            &entry,
            StepSpec::Branch(Box::new(BranchStepSpec {
                on: json!(format!("facts.{}", var_set_fact(name))),
                when_true: following,
                when_false: on_missing,
            })),
            at,
        );
        following = entry;
    }
    following
}

/// What the fill turn of a conversation says (FLD-5, FLD-6): the field, what
/// it is, and what to do when it cannot be found.
fn fill_text(name: &str, ty: &IOType, description: Option<&str>) -> String {
    let what = description.map_or_else(String::new, |d| format!(" ({d})"));
    format!(
        "The field `{name}` of type {}{what} still has no value. Find it in the conversation, \
         the files or the services, and call `loop` with action `fill`. If you cannot find it, \
         say so and name the field. Do not redo or change any other work.",
        type_word(ty)
    )
}

fn type_word(ty: &IOType) -> &'static str {
    match ty {
        IOType::String => "string",
        IOType::File => "file",
        IOType::Artifact => "artifact",
        IOType::Number => "number",
        IOType::Boolean => "boolean",
        IOType::Json => "json",
    }
}

fn reminder_text(name: &str, ty: &IOType, description: Option<&str>) -> String {
    let ty = match ty {
        IOType::String => "a string",
        IOType::File => "a workspace file path",
        IOType::Artifact => "an artifact {id, digest}",
        IOType::Number => "a number",
        IOType::Boolean => "a boolean",
        IOType::Json => "a JSON value",
    };
    let what = description.map_or_else(String::new, |d| format!(" ({d})"));
    format!(
        "Your task is not finished: the required variable `{name}`{what} is not set. Set it \
         now with the harness_vars_set tool (name \"{name}\", value: {ty}). Do not redo or \
         change any other work."
    )
}

/// When the workflow declares `item` variables, a step at the start of each
/// loop item (or pass) that clears them, continuing at `body`; returns the
/// body's new entry.
pub(super) fn lower_reset(
    w: &WorkflowSpec,
    b: &mut Builder,
    owner: &TaskSpec,
    body: &str,
) -> String {
    let item: Vec<&String> = w
        .variables
        .iter()
        .filter(|(_, v)| v.scope == VarScope::Item)
        .map(|(name, _)| name)
        .collect();
    if item.is_empty() {
        return body.to_string();
    }
    let id = format!("{}__reset", owner.name);
    let mut set = BTreeMap::new();
    for name in item {
        set.insert(var_fact(name), json!(null));
        set.insert(var_set_fact(name), json!(false));
    }
    b.add(
        &id,
        StepSpec::Assign(Box::new(AssignStepSpec {
            set,
            then: body.to_string(),
        })),
        origin(Some(&owner.name), "loop"),
    );
    id
}
