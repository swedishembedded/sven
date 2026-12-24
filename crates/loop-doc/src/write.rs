// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! From a harness bundle to changes of the shared document.
//!
//! Writing is a patch: the bundle is compared with what the document holds
//! and only what differs changes - a key set or removed, a range of an
//! instruction's characters replaced, a name inserted into or removed from
//! a task order. Loading a bundle into an empty document is the same patch
//! against nothing. Small changes are what make concurrent edits merge: two
//! people who change different keys, or different words of one instruction,
//! both keep their change.
//!
//! A bundle is checked whole before the transaction opens, so a write either
//! happens entirely or not at all.

use std::collections::{BTreeMap, BTreeSet};

use serde_yaml::{Mapping, Value};
use sven_harness_spec::edit::header_of;
use sven_harness_spec::HarnessBundle;
use yrs::{
    Any, Array, ArrayPrelim, ArrayRef, GetString, In, Map, MapPrelim, MapRef, Out, Text,
    TextPrelim, TextRef, TransactionMut,
};

use crate::read;
use crate::schema::{self, is_text_key, TASK_BODY, TASK_NAME};
use crate::Roots;

/// One authored task: its name, its keys, and the names of its `do:` body
/// when it has one.
struct TaskEntry {
    name: String,
    keys: Mapping,
    body: Option<Vec<String>>,
}

/// A bundle in the shape the document holds it, checked.
pub(crate) struct Prepared {
    header: String,
    top: Mapping,
    tasks: Vec<TaskEntry>,
    workflow: Vec<String>,
    imports: BTreeMap<String, String>,
    resources: BTreeMap<String, (Vec<u8>, bool)>,
}

/// Checks `bundle` and puts it in the document's shape.
///
/// # Errors
///
/// A main document that is not YAML or not a map, a task without a name,
/// two tasks of one name, a `workflow` or `do` that is not a list of
/// tasks, a key that is not a string, or a YAML tag.
pub(crate) fn prepare(bundle: &HarnessBundle) -> Result<Prepared, String> {
    let value: Value = serde_yaml::from_str(&bundle.document)
        .map_err(|e| format!("the document is not YAML: {e}"))?;
    let mut top = match value {
        Value::Mapping(map) => map,
        Value::Null => Mapping::new(),
        _ => return Err("a harness document is a map of keys".into()),
    };
    check(&Value::Mapping(top.clone()), "")?;
    let mut tasks = Vec::new();
    let mut seen = BTreeSet::new();
    let workflow = match top.remove(schema::WORKFLOW) {
        None => Vec::new(),
        Some(list) => collect(&list, schema::WORKFLOW, &mut tasks, &mut seen)?,
    };
    Ok(Prepared {
        header: header_of(&bundle.document),
        top,
        tasks,
        workflow,
        imports: bundle.imports.clone(),
        resources: bundle
            .resources
            .iter()
            .map(|(path, r)| (path.clone(), (r.content.clone(), r.executable)))
            .collect(),
    })
}

/// Refuses what the document cannot hold: a key that is not a string and a
/// YAML tag, which JSON (and so every other editor) does not have.
fn check(value: &Value, at: &str) -> Result<(), String> {
    match value {
        Value::Mapping(map) => map.iter().try_for_each(|(k, v)| {
            let key = k
                .as_str()
                .ok_or_else(|| format!("`{at}`: a key is a string, not {k:?}"))?;
            check(v, &join(at, key))
        }),
        Value::Sequence(items) => items
            .iter()
            .enumerate()
            .try_for_each(|(i, v)| check(v, &join(at, &i.to_string()))),
        Value::Tagged(_) => Err(format!("`{at}`: a YAML tag is not part of the language")),
        _ => Ok(()),
    }
}

fn join(at: &str, key: &str) -> String {
    if at.is_empty() {
        key.to_string()
    } else {
        format!("{at}.{key}")
    }
}

/// The names of the tasks of `list`, collecting each task (and those of its
/// body) into `tasks`.
fn collect(
    list: &Value,
    at: &str,
    tasks: &mut Vec<TaskEntry>,
    seen: &mut BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let Value::Sequence(items) = list else {
        return Err(format!("`{at}` is a list of tasks"));
    };
    let mut names = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let name = item
            .get(TASK_NAME)
            .and_then(Value::as_str)
            .filter(|_| item.is_mapping())
            .ok_or_else(|| format!("`{at}.{index}`: a task is a map with a `name`"))?
            .to_string();
        if !seen.insert(name.clone()) {
            return Err(format!(
                "two tasks are named `{name}`; a task's name is its id"
            ));
        }
        let body = match item.get(TASK_BODY) {
            None => None,
            Some(body) => Some(collect(body, &format!("tasks.{name}.do"), tasks, seen)?),
        };
        let keys = item.as_mapping().cloned().unwrap_or_default();
        names.push(name.clone());
        tasks.push(TaskEntry { name, keys, body });
    }
    Ok(names)
}

/// Makes the document hold `prepared`, changing only what differs.
pub(crate) fn write(txn: &mut TransactionMut, roots: &Roots, prepared: &Prepared) {
    patch_map(txn, &roots.document, &prepared.top, &[]);
    let wanted: BTreeSet<&str> = prepared.tasks.iter().map(|t| t.name.as_str()).collect();
    let stale: Vec<String> = roots
        .tasks
        .keys(&*txn)
        .filter(|k| !wanted.contains(k))
        .map(str::to_string)
        .collect();
    for name in stale {
        roots.tasks.remove(txn, &name);
    }
    for task in &prepared.tasks {
        let map = match roots.tasks.get(&*txn, &task.name) {
            Some(Out::YMap(map)) => map,
            _ => roots
                .tasks
                .insert(txn, task.name.as_str(), MapPrelim::default()),
        };
        patch_map(txn, &map, &task.keys, &[TASK_NAME, TASK_BODY]);
        match &task.body {
            Some(names) => {
                let body = match map.get(&*txn, TASK_BODY) {
                    Some(Out::YArray(body)) => body,
                    _ => map.insert(txn, TASK_BODY, ArrayPrelim::default()),
                };
                patch_names(txn, &body, names);
            }
            None => {
                if map.get(&*txn, TASK_BODY).is_some() {
                    map.remove(txn, TASK_BODY);
                }
            }
        }
    }
    patch_names(txn, &roots.workflow, &prepared.workflow);
    let header = match roots.meta.get(&*txn, schema::META_HEADER) {
        Some(Out::YText(text)) => text,
        _ => roots
            .meta
            .insert(txn, schema::META_HEADER, TextPrelim::new("")),
    };
    patch_text(txn, &header, &prepared.header);
    if roots.meta.get(&*txn, schema::META_FORMAT) != Some(Out::Any(Any::from(schema::FORMAT))) {
        roots.meta.insert(txn, schema::META_FORMAT, schema::FORMAT);
    }
    write_imports(txn, roots, &prepared.imports);
    write_resources(txn, roots, &prepared.resources);
}

fn write_imports(txn: &mut TransactionMut, roots: &Roots, imports: &BTreeMap<String, String>) {
    let stale: Vec<String> = roots
        .imports
        .keys(&*txn)
        .filter(|k| !imports.contains_key(*k))
        .map(str::to_string)
        .collect();
    for path in stale {
        roots.imports.remove(txn, &path);
    }
    for (path, text) in imports {
        match roots.imports.get(&*txn, path) {
            Some(Out::YText(current)) => patch_text(txn, &current, text),
            _ => {
                roots
                    .imports
                    .insert(txn, path.as_str(), TextPrelim::new(text.as_str()));
            }
        }
    }
}

fn write_resources(
    txn: &mut TransactionMut,
    roots: &Roots,
    resources: &BTreeMap<String, (Vec<u8>, bool)>,
) {
    let current = read::resources(&*txn, roots);
    let stale: Vec<String> = roots
        .resources
        .keys(&*txn)
        .filter(|k| !resources.contains_key(*k))
        .map(str::to_string)
        .collect();
    for path in stale {
        roots.resources.remove(txn, &path);
    }
    for (path, (content, executable)) in resources {
        let same = current
            .get(path)
            .is_some_and(|r| &r.content == content && r.executable == *executable);
        if !same {
            let entry = MapPrelim::from([
                ("content", In::Any(Any::Buffer(content.as_slice().into()))),
                ("executable", In::Any(Any::Bool(*executable))),
            ]);
            roots.resources.insert(txn, path.as_str(), entry);
        }
    }
}

/// A new shared value for `value`, written under `key` (none in a list).
fn prelim(value: &Value, key: Option<&str>) -> In {
    match value {
        Value::String(s) if key.is_some_and(is_text_key) => {
            In::Text(TextPrelim::new(s.as_str()).into())
        }
        Value::Sequence(items) => In::Array(items.iter().map(|v| prelim(v, None)).collect()),
        Value::Mapping(map) => In::Map(
            map.iter()
                .filter_map(|(k, v)| {
                    let k = k.as_str()?;
                    Some((k.to_string(), prelim(v, Some(k))))
                })
                .collect(),
        ),
        other => In::Any(scalar(other)),
    }
}

/// A scalar as a shared value: numbers as JavaScript numbers.
fn scalar(value: &Value) -> Any {
    match value {
        Value::Bool(b) => Any::Bool(*b),
        Value::Number(n) => Any::Number(n.as_f64().unwrap_or_default()),
        Value::String(s) => Any::from(s.as_str()),
        _ => Any::Null,
    }
}

/// Makes `map` hold `desired`, leaving the keys `skip` names alone.
fn patch_map(txn: &mut TransactionMut, map: &MapRef, desired: &Mapping, skip: &[&str]) {
    let wanted: BTreeMap<&str, &Value> = desired
        .iter()
        .filter_map(|(k, v)| Some((k.as_str()?, v)))
        .filter(|(k, _)| !skip.contains(k))
        .collect();
    let stale: Vec<String> = map
        .keys(&*txn)
        .filter(|k| !skip.contains(k) && !wanted.contains_key(*k))
        .map(str::to_string)
        .collect();
    for key in stale {
        map.remove(txn, &key);
    }
    for (key, value) in wanted {
        match (map.get(&*txn, key), value) {
            (Some(Out::YMap(inner)), Value::Mapping(d)) => patch_map(txn, &inner, d, &[]),
            (Some(Out::YArray(inner)), Value::Sequence(d)) => patch_list(txn, &inner, d),
            (Some(Out::YText(text)), Value::String(s)) if is_text_key(key) => {
                patch_text(txn, &text, s);
            }
            (Some(Out::Any(any)), v)
                if !matches!(v, Value::Sequence(_) | Value::Mapping(_))
                    && !(is_text_key(key) && v.is_string())
                    && any == scalar(v) => {}
            _ => {
                map.insert(txn, key, prelim(value, Some(key)));
            }
        }
    }
}

/// Makes a list hold `desired`: what both share at their start and end
/// stays, the rest between is replaced.
fn patch_list(txn: &mut TransactionMut, array: &ArrayRef, desired: &[Value]) {
    let current: Vec<Value> = array.iter(&*txn).map(|o| read::value(&*txn, &o)).collect();
    let (prefix, suffix) = common_ends(&current, desired);
    let removed = current.len() - prefix - suffix;
    if removed > 0 {
        array.remove_range(txn, index(prefix), index(removed));
    }
    for (offset, value) in desired[prefix..desired.len() - suffix].iter().enumerate() {
        array.insert(txn, index(prefix + offset), prelim(value, None));
    }
}

/// Makes an array of task names hold `desired` with as few insertions and
/// removals as possible (a longest common subsequence), so a moved task is
/// one removal and one insertion and every other name keeps its place.
fn patch_names(txn: &mut TransactionMut, array: &ArrayRef, desired: &[String]) {
    // Anything that is not a name never matches and so is removed.
    let current: Vec<Option<String>> = array
        .iter(&*txn)
        .map(|out| match out {
            Out::Any(Any::String(name)) => Some(name.to_string()),
            _ => None,
        })
        .collect();
    let (n, m) = (current.len(), desired.len());
    // lcs[i][j]: the longest common subsequence of current[i..], desired[j..].
    let mut lcs = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if current[i].as_deref() == Some(desired[j].as_str()) {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut at) = (0, 0, 0);
    while i < n || j < m {
        if i < n && j < m && current[i].as_deref() == Some(desired[j].as_str()) {
            i += 1;
            j += 1;
            at += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            array.insert(txn, index(at), desired[j].as_str());
            j += 1;
            at += 1;
        } else {
            array.remove(txn, index(at));
            i += 1;
        }
    }
}

/// Replaces the characters of `text` that differ from `desired`: one
/// removal and one insertion between the common start and end. Offsets
/// count UTF-16 code units, as JavaScript strings do.
fn patch_text(txn: &mut TransactionMut, text: &TextRef, desired: &str) {
    let current = text.get_string(&*txn);
    if current == desired {
        return;
    }
    let old: Vec<char> = current.chars().collect();
    let new: Vec<char> = desired.chars().collect();
    let (prefix, suffix) = common_ends(&old, &new);
    let units = |chars: &[char]| chars.iter().map(|c| c.len_utf16()).sum::<usize>();
    let start = units(&old[..prefix]);
    let removed = units(&old[prefix..old.len() - suffix]);
    if removed > 0 {
        text.remove_range(txn, index(start), index(removed));
    }
    let inserted: String = new[prefix..new.len() - suffix].iter().collect();
    if !inserted.is_empty() {
        text.insert(txn, index(start), &inserted);
    }
}

/// How many items `a` and `b` share at their start, and then at their end
/// (never overlapping the start).
fn common_ends<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    (prefix, suffix)
}

/// A shared-type index. Documents are far smaller than 4 GiB, so an index
/// past `u32` is a bug, not an input.
fn index(i: usize) -> u32 {
    u32::try_from(i).expect("a loop document is smaller than 4 GiB")
}
