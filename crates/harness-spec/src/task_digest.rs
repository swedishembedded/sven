// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The digest of each authored task's definition.
//!
//! A task's name is its identity: stable across reordering, reformatting and
//! edits to other tasks. Its digest covers what the task *is* as written -
//! its own keys (with the tasks of its `do:` body), the agent block every
//! task runs as, each gate and variable it names, and for a `use` task the
//! plan digest of the workflow it imports - in canonical JSON, so key order
//! and formatting never move it. Execution order is not part of it: moving or
//! inserting another task leaves it as it was. A later revision compares
//! these digests to tell which tasks are unchanged.
//!
//! What a task reads from earlier tasks (`{{ tasks.plan.output }}`) is a data
//! binding, not part of its definition; a reader that needs "unchanged and
//! fed the same" follows the bindings of the plan view.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in evolving long-running agent
//! programs without repeating finished work then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::gate_steps::split_metric;
use crate::workflow::{Check, TaskSpec, WorkflowSpec};

/// The task-digest format version, stamped into every digest input.
pub const TASK_DIGEST_FORMAT: &str = "harness-task/1";

/// The digest of every task of `workflow`, by name. `raw` is the document as
/// written (its JSON form), from which each task's own keys are read.
#[must_use]
pub(crate) fn task_digests(raw: &Value, workflow: &WorkflowSpec) -> BTreeMap<String, String> {
    let mut written = BTreeMap::new();
    collect_raw_tasks(raw.get("workflow"), &mut written);
    workflow
        .all_tasks()
        .into_iter()
        .map(|task| {
            let mut gates = BTreeSet::new();
            gates_of(task, &mut gates);
            let pick = |section: &str, names: &BTreeSet<String>| -> Value {
                names
                    .iter()
                    .filter_map(|name| {
                        raw.get(section)
                            .and_then(|s| s.get(name))
                            .map(|v| (name.clone(), v.clone()))
                    })
                    .collect::<serde_json::Map<_, _>>()
                    .into()
            };
            let variables: BTreeSet<String> = task
                .vars
                .keys()
                .chain(task.body.iter().flat_map(|b| b.vars.keys()))
                .cloned()
                .collect();
            let import = task
                .use_import
                .as_ref()
                .and_then(|alias| workflow.resolved.get(alias))
                .map(|imported| imported.digest.clone());
            let input = json!({
                "format": TASK_DIGEST_FORMAT,
                "task": written.get(task.name.as_str()).cloned().unwrap_or(Value::Null),
                "agent": raw.get("agent").cloned().unwrap_or(Value::Null),
                "gates": pick("gates", &gates),
                "variables": pick("variables", &variables),
                "import": import,
            });
            let mut hasher = Sha256::new();
            // serde_json's maps are sorted, so this text is canonical.
            hasher.update(serde_json::to_string(&input).unwrap_or_default());
            (task.name.clone(), format!("{:x}", hasher.finalize()))
        })
        .collect()
}

/// Every task object of a `workflow:` list and of the `do:` lists inside
/// it, by its `name`.
pub(crate) fn collect_raw_tasks<'a>(list: Option<&'a Value>, out: &mut BTreeMap<&'a str, Value>) {
    for task in list.and_then(Value::as_array).into_iter().flatten() {
        if let Some(name) = task.get("name").and_then(Value::as_str) {
            out.insert(name, task.clone());
        }
        collect_raw_tasks(task.get("do"), out);
    }
}

/// The gates a task (and the tasks of its body) runs.
fn gates_of(task: &TaskSpec, out: &mut BTreeSet<String>) {
    for check in &task.verify {
        match check {
            Check::Gate(name) | Check::Soft(name) => {
                out.insert(name.clone());
            }
            Check::Metric(metric) => {
                out.extend(split_metric(&metric.metric).map(|(gate, _)| gate.to_string()));
            }
            Check::Artifact(_) => {}
        }
    }
    if let Some(until) = &task.until {
        out.extend(split_metric(&until.metric).map(|(gate, _)| gate.to_string()));
    }
    if let Some(corrections) = &task.corrections {
        out.insert(corrections.check.clone());
        out.insert(corrections.accept.clone());
    }
    if let Some(failure) = task
        .for_each
        .as_ref()
        .and_then(|f| f.on_item_failure.as_ref())
    {
        out.extend(failure.verify.iter().cloned());
    }
    for child in &task.body {
        gates_of(child, out);
    }
}
