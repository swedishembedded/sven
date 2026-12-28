// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Reading a workflow document (`api_version: "2"`, ADR 0005).
//!
//! A document is decoded into a typed AST ([`crate::workflow`]), checked with
//! errors written for its author ([`crate::workflow_validate`]) and lowered
//! ([`crate::lower`]) into the step specification the plan compiler works on.
//! There is no second interpreter: the machine runs the lowered steps.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::HarnessError;
use crate::steps::HarnessSpec;
use crate::workflow::{
    ArtifactCheck, Check, CommandGate, GateDef, MetricCheck, SuccessSpec, TaskSpec, WorkflowSpec,
};

const TOP_LEVEL_KEYS: [&str; 14] = [
    "variables",
    "imports",
    "on_failure",
    "api_version",
    "name",
    "description",
    "inputs",
    "outputs",
    "agent",
    "execution",
    "capabilities",
    "gates",
    "workflow",
    "success",
];

/// Decodes `section` as `T`, naming where in the document it was.
fn decode<T: DeserializeOwned>(section: Value, where_: &str) -> Result<T, HarnessError> {
    serde_json::from_value(section).map_err(|e| HarnessError::Parse(format!("{where_}: {e}")))
}

/// Decodes a workflow document from its raw value.
///
/// # Errors
///
/// [`HarnessError::Parse`] for an unknown key or a wrongly shaped section,
/// naming the section.
pub fn parse_workflow(value: Value) -> Result<WorkflowSpec, HarnessError> {
    let Value::Object(mut map) = value else {
        return Err(HarnessError::Parse(
            "a workflow document is a map".to_string(),
        ));
    };
    if map.contains_key("goal") {
        return Err(HarnessError::Parse(
            "`goal`: a loop has no goal of its own; give the goal to the task whose agent works \
             toward it (`goal:` on a task)"
                .into(),
        ));
    }
    if let Some(unknown) = map.keys().find(|k| !TOP_LEVEL_KEYS.contains(&k.as_str())) {
        return Err(HarnessError::Parse(format!(
            "unknown top-level field `{unknown}` (known: {})",
            TOP_LEVEL_KEYS.join(", ")
        )));
    }
    let mut take = |key: &str| map.remove(key);
    let name = match take("name") {
        Some(Value::String(name)) => name,
        _ => {
            return Err(HarnessError::Parse(
                "`name` is required and a string".into(),
            ))
        }
    };
    let description = take("description")
        .map(|v| decode::<String>(v, "description"))
        .transpose()?;
    let inputs = take("inputs").map(|v| decode(v, "inputs")).transpose()?;
    let outputs = take("outputs").map(|v| decode(v, "outputs")).transpose()?;
    let agent = take("agent")
        .map(|v| decode(v, "agent"))
        .transpose()?
        .unwrap_or_default();
    let execution = take("execution")
        .map(|v| decode(v, "execution"))
        .transpose()?
        .unwrap_or_default();
    let capabilities = take("capabilities")
        .map(|v| decode(v, "capabilities"))
        .transpose()?;
    let gates = parse_gates(take("gates"))?;
    let workflow = parse_workflow_tasks(take("workflow"))?;
    let success = take("success")
        .map(|v| decode::<SuccessSpec>(v, "success"))
        .transpose()?
        .unwrap_or_default();
    let on_failure = take("on_failure")
        .map(|v| decode(v, "on_failure"))
        .transpose()?
        .unwrap_or_default();
    let variables = take("variables")
        .map(|v| decode(v, "variables"))
        .transpose()?
        .unwrap_or_default();
    let imports = take("imports")
        .map(|v| decode(v, "imports"))
        .transpose()?
        .unwrap_or_default();
    Ok(WorkflowSpec {
        name,
        description,
        inputs,
        outputs,
        agent,
        execution,
        capabilities,
        gates,
        workflow,
        success,
        on_failure,
        imports,
        variables,
        resolved: std::collections::BTreeMap::new(),
    })
}

fn parse_gates(
    section: Option<Value>,
) -> Result<std::collections::BTreeMap<String, GateDef>, HarnessError> {
    let mut gates = std::collections::BTreeMap::new();
    let Some(section) = section else {
        return Ok(gates);
    };
    let Value::Object(map) = section else {
        return Err(HarnessError::Parse("`gates` is a map of gates".into()));
    };
    for (name, raw) in map {
        let where_ = format!("gates.{name}");
        let kind = raw.as_object().map(|o| {
            (
                o.contains_key("command") || o.contains_key("run"),
                o.contains_key("artifact"),
                o.contains_key("person"),
            )
        });
        let gate = match kind {
            Some((true, false, false)) => GateDef::Command(decode::<CommandGate>(raw, &where_)?),
            Some((false, true, false)) => GateDef::Artifact(decode::<ArtifactCheck>(raw, &where_)?),
            Some((false, false, true)) => GateDef::Person(decode(raw, &where_)?),
            _ => {
                return Err(HarnessError::Parse(format!(
                    "{where_}: a gate has exactly one of `command` (run an argv), `run` (run a \
                     script), `artifact` (a file must exist) or `person` (a person decides)"
                )))
            }
        };
        gates.insert(name, gate);
    }
    Ok(gates)
}

fn parse_check(raw: Value, where_: &str) -> Result<Check, HarnessError> {
    match raw {
        Value::String(name) => Ok(Check::Gate(name)),
        Value::Object(mut map) if map.contains_key("artifact") => Ok(Check::Artifact(decode(
            Value::Object(std::mem::take(&mut map)),
            where_,
        )?)),
        Value::Object(map) if map.contains_key("gate") => {
            let (Some(Value::String(name)), Some(Value::Bool(false)), 2) = (
                map.get("gate").cloned(),
                map.get("required").cloned(),
                map.len(),
            ) else {
                return Err(HarnessError::Parse(format!(
                    "{where_}: write `{{gate: <name>, required: false}}` for a check whose result \
                     is recorded and never fails the task"
                )));
            };
            Ok(Check::Soft(name))
        }
        Value::Object(mut map) if map.contains_key("metric") => {
            let metric = match map.remove("metric") {
                Some(Value::String(metric)) => metric,
                _ => return Err(HarnessError::Parse(format!("{where_}: `metric` is a string"))),
            };
            let keys: crate::workflow::ThresholdKeys = decode(Value::Object(map), where_)?;
            let threshold = keys
                .threshold()
                .map_err(|e| HarnessError::Parse(format!("{where_}: metric `{metric}`: {e}")))?;
            Ok(Check::Metric(MetricCheck { metric, threshold }))
        }
        _ => Err(HarnessError::Parse(format!(
            "{where_}: a check is a gate name, `{{artifact: path}}` or `{{metric: gate.name, gte: N}}`"
        ))),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTask {
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    task: String,
    #[serde(default, rename = "use")]
    use_import: Option<String>,
    #[serde(default)]
    with: std::collections::BTreeMap<String, Value>,
    #[serde(default)]
    command: Option<Value>,
    #[serde(default)]
    goal: Option<Value>,
    #[serde(default)]
    tools: Option<Vec<String>>,
    #[serde(default)]
    when: Option<Value>,
    #[serde(default)]
    follow_ups: Vec<crate::workflow::FollowUp>,
    #[serde(default)]
    outputs: Vec<String>,
    #[serde(default)]
    verify: Vec<Value>,
    #[serde(default)]
    repair: Option<crate::workflow::Repair>,
    #[serde(default)]
    for_each: Option<crate::workflow::ForEach>,
    #[serde(default)]
    until: Option<RawUntil>,
    #[serde(default)]
    model_only: bool,
    #[serde(default)]
    system: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    schema: Option<Value>,
    #[serde(default)]
    sampling: Option<crate::workflow::Sampling>,
    #[serde(default)]
    thinking: Option<crate::workflow::Thinking>,
    #[serde(default)]
    turn: Option<crate::workflow::TurnBounds>,
    #[serde(default)]
    allowance: Option<Value>,
    #[serde(default)]
    max_repeated_results: Option<u32>,
    #[serde(default)]
    attach: Vec<String>,
    #[serde(default)]
    publish: Vec<String>,
    #[serde(default)]
    retry: Option<crate::workflow::RetryPolicy>,
    #[serde(default)]
    effect: Option<crate::workflow::TaskEffect>,
    #[serde(default)]
    corrections: Option<crate::workflow::Corrections>,
    #[serde(default)]
    checkpoint: Option<crate::workflow::CheckpointPolicy>,
    #[serde(default)]
    conversation: Option<String>,
    #[serde(default)]
    context: Option<crate::steps::StepContext>,
    #[serde(default)]
    done: Option<String>,
    #[serde(default, rename = "do")]
    body: Vec<Value>,
    #[serde(default)]
    vars: std::collections::BTreeMap<String, crate::vars::VarUse>,
}

/// `until:`; the comparison keys are collected and checked by
/// [`crate::workflow::ThresholdKeys`], which rejects unknown ones (serde cannot combine
/// `flatten` with `deny_unknown_fields`).
#[derive(serde::Deserialize)]
struct RawUntil {
    metric: String,
    max_iterations: u64,
    #[serde(flatten)]
    threshold: std::collections::BTreeMap<String, Value>,
}

fn parse_workflow_tasks(section: Option<Value>) -> Result<Vec<TaskSpec>, HarnessError> {
    let Some(Value::Array(items)) = section else {
        return Err(HarnessError::Parse(
            "`workflow` is required and is a list of tasks".into(),
        ));
    };
    parse_tasks(items, "workflow")
}

/// Every task of `items`; a mistake in one task does not hide another's.
fn parse_tasks(items: Vec<Value>, list: &str) -> Result<Vec<TaskSpec>, HarnessError> {
    HarnessError::gather(items.into_iter().enumerate().map(|(index, raw)| {
        let label = raw
            .get("name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("{list}[{index}]"), |n| format!("task `{n}`"));
        parse_task(raw, &label)
    }))
}

fn parse_task(raw: Value, label: &str) -> Result<TaskSpec, HarnessError> {
    let raw: RawTask = decode(raw, label)?;
    let verify = raw
        .verify
        .into_iter()
        .enumerate()
        .map(|(i, check)| parse_check(check, &format!("{label}: verify[{i}]")))
        .collect::<Result<_, _>>()?;
    let until = raw
        .until
        .map(|u| {
            let keys: crate::workflow::ThresholdKeys =
                decode(Value::Object(u.threshold.into_iter().collect()), label)?;
            let threshold = keys
                .threshold()
                .map_err(|e| HarnessError::Parse(format!("{label}: until: {e}")))?;
            Ok::<_, HarnessError>(crate::workflow::Until {
                metric: u.metric,
                threshold,
                max_iterations: u.max_iterations,
            })
        })
        .transpose()?;
    let body = parse_tasks(raw.body, &format!("{label}: do"))?;
    let command = raw
        .command
        .map(|value| task_command(value, label))
        .transpose()?;
    Ok(TaskSpec {
        name: raw.name,
        description: raw.description,
        task: raw.task,
        tools: raw.tools,
        when: raw.when,
        follow_ups: raw.follow_ups,
        outputs: raw.outputs,
        verify,
        repair: raw.repair,
        for_each: raw.for_each,
        until,
        model_only: raw.model_only,
        system: raw.system,
        model: raw.model,
        schema: raw.schema,
        sampling: raw.sampling,
        thinking: raw.thinking,
        turn: raw.turn,
        allowance: raw.allowance,
        max_repeated_results: raw.max_repeated_results,
        attach: raw.attach,
        publish: raw.publish,
        retry: raw.retry,
        effect: raw.effect,
        corrections: raw.corrections,
        checkpoint: raw.checkpoint,
        use_import: raw.use_import,
        with: raw.with,
        command,
        goal: raw
            .goal
            .map(|g| crate::workflow_goal::TaskGoal::from_value(g, label))
            .transpose()?,
        conversation: raw.conversation,
        vars: raw.vars,
        context: raw.context,
        done: raw.done,
        body,
    })
}

/// A task's `command`: an argv list, a script, or a command gate's object.
fn task_command(value: Value, label: &str) -> Result<CommandGate, HarnessError> {
    let where_ = format!("{label}: command");
    let object = match value {
        argv @ Value::Array(_) => serde_json::json!({ "command": argv }),
        script @ Value::String(_) => serde_json::json!({ "run": script }),
        object @ Value::Object(_) => object,
        _ => {
            return Err(HarnessError::Parse(format!(
                "{where_}: an argv list, a script, or a command gate's object"
            )))
        }
    };
    decode(object, &where_)
}

/// Decodes, validates and lowers a workflow document into the step spec the
/// shared validator and plan compiler take. `resolved` holds the interface of
/// each import the package resolved, by alias.
///
/// # Errors
///
/// A decoding error, the first authoring-level validation failure, an import
/// that is not in `resolved`, or a `use` that does not fit the interface of
/// what it uses.
pub fn lower_document_with(
    value: Value,
    resolved: std::collections::BTreeMap<String, crate::workflow::Imported>,
) -> Result<HarnessSpec, HarnessError> {
    let mut workflow = parse_workflow(value.clone())?;
    workflow.resolved = resolved;
    crate::workflow_validate::validate(&workflow)?;
    let mut spec = crate::lower::lower(&workflow)?;
    if let Some(lowering) = spec.lowering.as_mut() {
        lowering.task_digests = crate::task_digest::task_digests(&value, &workflow);
    }
    Ok(spec)
}

/// The `imports` of a raw workflow document, alias to path as written.
///
/// # Errors
///
/// [`HarnessError::Parse`] when `imports` is not a map of strings.
pub fn imports_of(
    value: &Value,
) -> Result<std::collections::BTreeMap<String, String>, HarnessError> {
    match value.get("imports") {
        None => Ok(std::collections::BTreeMap::new()),
        Some(section) => decode(section.clone(), "imports"),
    }
}
