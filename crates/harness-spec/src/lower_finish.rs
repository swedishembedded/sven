// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The end of a lowering: the success checks, the outputs, the failures a
//! workflow returns, and the marking of the steps whose turns are taken in
//! the conversation.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use serde_json::{json, Value};

use crate::error::HarnessError;
use crate::lower_checks::{lower_checks, Builder, Kind, Phase, Resolved};
use crate::lower_context::{Context, LoopVars};
use crate::rewrite::rewrite_value;
use crate::steps::{ReturnStepSpec, StepContext, StepSpec};
use crate::workflow::{OnFailure, TaskSpec, WorkflowSpec};

/// The id of the step the run returns from.
pub(super) const COMPLETE: &str = "complete";

/// The fact an iteration's summary is stored under.
pub(super) fn summary_fact(task: &TaskSpec) -> String {
    format!("work_{}", task.name)
}

pub(super) fn lower_success(cx: &Context<'_>, b: &mut Builder) -> Result<String, HarnessError> {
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

pub(super) fn outputs_value(cx: &Context<'_>) -> Result<Value, HarnessError> {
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
pub(super) fn returning_failures(cx: &Context<'_>, b: &mut Builder) -> Result<(), HarnessError> {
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
pub(super) fn mark_conversation_steps(w: &WorkflowSpec, b: &mut Builder) {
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
