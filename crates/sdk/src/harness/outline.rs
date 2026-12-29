// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A revision as a pane lists it (SL-SPEC-014 JRN-6): the outline the host
//! writes with each accepted revision, so that no surface needs the compiler.
//!
//! It is the plan view folded to what a person reads: each step's title, kind
//! and one grey line, its checks, the fields it reads and sets and the steps it
//! takes its input from (what marks a later step stale, section 13). A
//! for-each lists the steps of its body once.
//!
//! Swedish Embedded AB implements solutions for showing a person the plan an
//! agent follows, step by step, for its clients. If your team needs expertise
//! in readable agent plans then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::collections::BTreeMap;

use serde_json::Value;
use sven_harness_spec::plan_view::{Node, NodeKind, PlanView};
use sven_harness_spec::HarnessBundle;
use sven_vocab::loop_plan::{LoopOutline, OutlineField, OutlineStep, StepContext, StepKind};

use crate::error::CallError;

/// The outline of the revision `bundle`.
///
/// # Errors
///
/// [`CallError::Precondition`] when the revision does not compile.
pub fn loop_outline(bundle: &HarnessBundle) -> Result<LoopOutline, CallError> {
    let view = super::harness_plan_view(bundle)?;
    let document: Value = serde_yaml::from_str::<serde_yaml::Value>(&bundle.document)
        .ok()
        .and_then(|v| serde_json::to_value(v).ok())
        .unwrap_or(Value::Null);
    let agent_context = document
        .pointer("/agent/context")
        .and_then(Value::as_str)
        .map_or(StepContext::Own, context_word);
    let by_id: BTreeMap<&str, &Node> = view.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let steps = view
        .nodes
        .iter()
        .filter(|n| n.parent.is_none() && is_task(n))
        .map(|n| step(n, &by_id, &view, agent_context))
        .collect();
    let fields = view
        .inputs
        .iter()
        .map(|f| (f, true))
        .chain(view.variables.iter().map(|f| (f, false)))
        .map(|(f, input)| OutlineField {
            name: f.name.clone(),
            description: f.description.clone().unwrap_or_default(),
            required: input && f.required.unwrap_or(false),
            default: None,
        })
        .collect();
    Ok(LoopOutline {
        name: view.name.clone(),
        steps,
        fields,
    })
}

fn is_task(node: &Node) -> bool {
    matches!(
        node.kind,
        NodeKind::Agent
            | NodeKind::Model
            | NodeKind::Use
            | NodeKind::Command
            | NodeKind::ForEach
            | NodeKind::Until
    )
}

fn context_word(word: &str) -> StepContext {
    if word == "conversation" {
        StepContext::Conversation
    } else {
        StepContext::Own
    }
}

fn step(
    node: &Node,
    by_id: &BTreeMap<&str, &Node>,
    view: &PlanView,
    agent_context: StepContext,
) -> OutlineStep {
    let definition = node.definition.clone().unwrap_or(Value::Null);
    let text = |key: &str| definition.get(key).and_then(Value::as_str);
    let kind = match node.kind {
        NodeKind::Command => StepKind::Command,
        NodeKind::ForEach | NodeKind::Until => StepKind::ForEach,
        _ => StepKind::Message,
    };
    let list = definition
        .pointer("/for_each/source/variable")
        .or_else(|| definition.pointer("/for_each/source/input"))
        .and_then(Value::as_str);
    let line = match kind {
        StepKind::Command => match definition.get("command") {
            Some(Value::Array(argv)) => argv
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
            Some(Value::String(script)) => script.lines().next().unwrap_or("").to_string(),
            _ => String::new(),
        },
        StepKind::ForEach => list
            .map(|name| format!("for each of {name}"))
            .unwrap_or_default(),
        _ => text("task")
            .and_then(|t| t.lines().next())
            .unwrap_or("")
            .to_string(),
    };
    let prompt = match kind {
        StepKind::Command => match definition.get("command") {
            Some(Value::Array(argv)) => argv
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" "),
            Some(Value::String(script)) => script.clone(),
            _ => String::new(),
        },
        StepKind::ForEach | StepKind::Unknown => String::new(),
        StepKind::Message => text("task").unwrap_or_default().to_string(),
    };
    let mut reads_fields: Vec<String> = granted(&definition, &["read"]);
    let mut sets_fields: Vec<String> = granted(&definition, &["write", "required"]);
    // The list a for-each runs over is read when it begins.
    reads_fields.extend(list.map(str::to_string));
    let mut reads_steps = Vec::new();
    for binding in &view.bindings {
        if binding.to == node.id {
            if let Some(name) = binding
                .from
                .strip_prefix("$input/")
                .or_else(|| binding.from.strip_prefix("$variable/"))
            {
                reads_fields.push(name.to_string());
            } else if by_id.contains_key(binding.from.as_str()) {
                reads_steps.push(binding.from.clone());
            }
        }
        if binding.from == node.id {
            if let Some(name) = binding.to.strip_prefix("$variable/") {
                sets_fields.push(name.to_string());
            }
        }
    }
    for list in [&mut reads_fields, &mut sets_fields, &mut reads_steps] {
        list.sort();
        list.dedup();
    }
    let context = text("context").map_or(agent_context, context_word);
    OutlineStep {
        name: node.id.clone(),
        title: text("description").unwrap_or(&node.id).to_string(),
        kind,
        line,
        prompt,
        done: text("done").unwrap_or_default().to_string(),
        protected: false,
        context,
        checks: node
            .children
            .iter()
            .filter_map(|id| by_id.get(id.as_str()))
            .filter(|n| n.kind == NodeKind::Check)
            .map(|n| n.id.rsplit('/').next().unwrap_or(&n.id).to_string())
            .collect(),
        reads_fields,
        sets_fields,
        reads_steps,
        body: node
            .children
            .iter()
            .filter_map(|id| by_id.get(id.as_str()))
            .filter(|n| is_task(n))
            .map(|n| step(n, by_id, view, agent_context))
            .collect(),
    }
}

/// The fields a task's `vars` grants in one of the ways `hows` names.
fn granted(definition: &Value, hows: &[&str]) -> Vec<String> {
    definition
        .get("vars")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, how)| how.as_str().is_some_and(|how| hows.contains(&how)))
        .map(|(name, _)| name.clone())
        .collect()
}
