// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! From the shared document back to a harness bundle.
//!
//! Every replica that holds the same document writes the same text: map keys
//! in a fixed order, tasks in the order of their arrays. What a merge can
//! leave behind is resolved the same way everywhere: a name listed twice is
//! written once (its first place, depth first), a name whose task was removed
//! is skipped, and a task no array reaches is written at the end of the
//! workflow and reported, so nothing anyone wrote disappears unseen.

use std::collections::{BTreeMap, BTreeSet};

use serde_yaml::{Mapping, Value};
use sven_harness_spec::edit::EditError;
use sven_harness_spec::resources::Resource;
use yrs::{Any, Array, ArrayRef, GetString, Map, MapRef, Out, ReadTxn};

use crate::schema::{self, TASK_BODY, TASK_NAME};
use crate::Roots;

/// The largest integer a JavaScript number holds exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A shared value as YAML.
pub(crate) fn value<T: ReadTxn>(txn: &T, out: &Out) -> Value {
    match out {
        Out::Any(any) => any_value(any),
        Out::YText(text) => Value::String(text.get_string(txn)),
        Out::YArray(array) => Value::Sequence(array.iter(txn).map(|o| value(txn, &o)).collect()),
        Out::YMap(map) => Value::Mapping(sorted(txn, map, &[])),
        _ => Value::Null,
    }
}

fn any_value(any: &Any) -> Value {
    match any {
        Any::Null | Any::Undefined | Any::Buffer(_) => Value::Null,
        Any::Bool(b) => Value::Bool(*b),
        Any::Number(n) => number(*n),
        Any::BigInt(n) => Value::Number((*n).into()),
        Any::String(s) => Value::String(s.to_string()),
        Any::Array(items) => Value::Sequence(items.iter().map(any_value).collect()),
        Any::Map(map) => {
            let entries: BTreeMap<&String, &Any> = map.iter().collect();
            Value::Mapping(
                entries
                    .into_iter()
                    .map(|(k, v)| (Value::String(k.clone()), any_value(v)))
                    .collect(),
            )
        }
    }
}

/// A number as YAML writes it: a whole number as an integer, as JavaScript
/// does not tell the two apart.
fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() <= MAX_SAFE_INTEGER {
        // Exact: a whole number within the safe range.
        #[allow(clippy::cast_possible_truncation)]
        Value::Number((n as i64).into())
    } else {
        Value::Number(n.into())
    }
}

/// A map's entries but `skip`, keys in byte order.
pub(crate) fn sorted<T: ReadTxn>(txn: &T, map: &MapRef, skip: &[&str]) -> Mapping {
    let mut entries: Vec<(String, Out)> = map
        .iter(txn)
        .filter(|(k, _)| !skip.contains(k))
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
        .into_iter()
        .map(|(k, v)| (Value::String(k), value(txn, &v)))
        .collect()
}

/// The strings of an array of names; anything else in it is no name.
pub(crate) fn names<T: ReadTxn>(txn: &T, array: &ArrayRef) -> Vec<String> {
    array
        .iter(txn)
        .filter_map(|out| match out {
            Out::Any(Any::String(name)) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

/// The main document's text, and what the merge left that a person must
/// resolve.
pub(crate) fn document<T: ReadTxn>(txn: &T, roots: &Roots) -> (String, Vec<EditError>) {
    let mut errors = Vec::new();
    let mut visited = BTreeSet::new();
    let mut workflow = tasks(txn, roots, &names(txn, &roots.workflow), &mut visited);
    let mut unplaced: Vec<String> = roots.tasks.keys(txn).map(str::to_string).collect();
    unplaced.sort();
    for name in unplaced {
        if visited.contains(&name) {
            continue;
        }
        workflow.extend(tasks(txn, roots, std::slice::from_ref(&name), &mut visited));
        errors.push(EditError {
            op: None,
            path: format!("tasks.{name}"),
            message: "this task lost its place when edits merged (the loop it was in was \
                      removed, or it was moved at the same time); it is shown at the end of \
                      the workflow: move it where it belongs or remove it"
                .into(),
        });
    }
    let mut top: Vec<(String, Value)> = sorted(txn, &roots.document, &[])
        .into_iter()
        .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v)))
        .collect();
    if !workflow.is_empty() {
        top.push((schema::WORKFLOW.to_string(), Value::Sequence(workflow)));
    }
    top.sort_by(|a, b| {
        (schema::top_level_rank(&a.0), &a.0).cmp(&(schema::top_level_rank(&b.0), &b.0))
    });
    let header = match roots.meta.get(txn, schema::META_HEADER) {
        Some(Out::YText(text)) => text.get_string(txn),
        _ => String::new(),
    };
    let body = if top.is_empty() {
        String::new()
    } else {
        let mapping: Mapping = top
            .into_iter()
            .map(|(k, v)| (Value::String(k), v))
            .collect();
        serde_yaml::to_string(&Value::Mapping(mapping)).unwrap_or_default()
    };
    (header + &body, errors)
}

/// The tasks `names` list, each with its body, skipping names already
/// written and names whose task is gone.
fn tasks<T: ReadTxn>(
    txn: &T,
    roots: &Roots,
    names_in_order: &[String],
    visited: &mut BTreeSet<String>,
) -> Vec<Value> {
    let mut written = Vec::new();
    for name in names_in_order {
        let Some(Out::YMap(task)) = roots.tasks.get(txn, name) else {
            continue;
        };
        if !visited.insert(name.clone()) {
            continue;
        }
        let mut mapping = Mapping::new();
        mapping.insert(TASK_NAME.into(), Value::String(name.clone()));
        mapping.extend(sorted(txn, &task, &[TASK_NAME, TASK_BODY]));
        if let Some(Out::YArray(body)) = task.get(txn, TASK_BODY) {
            let inner = names(txn, &body);
            mapping.insert(
                TASK_BODY.into(),
                Value::Sequence(tasks(txn, roots, &inner, visited)),
            );
        }
        written.push(Value::Mapping(mapping));
    }
    written
}

/// The imported workflows, by path.
pub(crate) fn imports<T: ReadTxn>(txn: &T, roots: &Roots) -> BTreeMap<String, String> {
    roots
        .imports
        .iter(txn)
        .filter_map(|(path, out)| match out {
            Out::YText(text) => Some((path.to_string(), text.get_string(txn))),
            Out::Any(Any::String(text)) => Some((path.to_string(), text.to_string())),
            _ => None,
        })
        .collect()
}

/// The skills and scripts, by path.
pub(crate) fn resources<T: ReadTxn>(txn: &T, roots: &Roots) -> BTreeMap<String, Resource> {
    roots
        .resources
        .iter(txn)
        .filter_map(|(path, out)| {
            let Out::YMap(entry) = out else { return None };
            let Some(Out::Any(Any::Buffer(content))) = entry.get(txn, "content") else {
                return None;
            };
            let executable = matches!(
                entry.get(txn, "executable"),
                Some(Out::Any(Any::Bool(true)))
            );
            Some((
                path.to_string(),
                Resource {
                    content: content.to_vec(),
                    executable,
                },
            ))
        })
        .collect()
}
