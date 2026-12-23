// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Key paths into a harness document, and what each edit operation does at
//! one.
//!
//! A path is dotted segments. `tasks.<name>` is the task of that name
//! wherever it is written (the `workflow:` list or a loop's `do:` body), so a
//! task is addressed by its stable id, never by its position; every other
//! first segment is a top-level key. Later segments are map keys, or indices
//! into a list. Names in the language are plain identifiers, so a segment
//! never holds a dot.
//!
//! The document is kept as a YAML value whose maps remember their key order,
//! so what an edit does not touch stays where it was.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in letting agents and people
//! change running agent programs safely then you can procure our services by
//! sending an email to info@swedishembedded.com.

use serde_yaml::{Mapping, Value};

/// Where a task is written: the path of segments from the document root to
/// its list, and its index in that list.
pub(crate) struct TaskPlace {
    pub list: Vec<Segment>,
    pub index: usize,
}

/// One step from a value to a part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    Key(String),
    Index(usize),
}

fn key(text: &str) -> Value {
    Value::String(text.to_string())
}

/// The names of every task, in document order.
pub(crate) fn task_names(document: &Value) -> Vec<String> {
    let mut names = Vec::new();
    walk_tasks(document.get("workflow"), &mut |task| {
        if let Some(name) = task.get("name").and_then(Value::as_str) {
            names.push(name.to_string());
        }
    });
    names
}

fn walk_tasks(list: Option<&Value>, visit: &mut dyn FnMut(&Value)) {
    for task in list.and_then(Value::as_sequence).into_iter().flatten() {
        visit(task);
        walk_tasks(task.get("do"), visit);
    }
}

/// Where the task named `name` is written.
pub(crate) fn find_task(document: &Value, name: &str) -> Option<TaskPlace> {
    fn search(list: &Value, at: Vec<Segment>, name: &str) -> Option<TaskPlace> {
        for (index, task) in list.as_sequence()?.iter().enumerate() {
            if task.get("name").and_then(Value::as_str) == Some(name) {
                return Some(TaskPlace { list: at, index });
            }
            if let Some(body) = task.get("do") {
                let mut inner = at.clone();
                inner.extend([Segment::Index(index), Segment::Key("do".into())]);
                if let Some(found) = search(body, inner, name) {
                    return Some(found);
                }
            }
        }
        None
    }
    search(
        document.get("workflow")?,
        vec![Segment::Key("workflow".into())],
        name,
    )
}

/// Why a path does not lead anywhere, in words that say what may be written.
pub(crate) fn unknown_task(document: &Value, name: &str) -> String {
    format!(
        "there is no task `{name}`; the tasks are: {}",
        task_names(document).join(", ")
    )
}

/// The segments `path` means in `document`, from the root.
///
/// # Errors
///
/// An empty path or segment, or a `tasks.<name>` naming no task.
pub(crate) fn resolve(document: &Value, path: &str) -> Result<Vec<Segment>, String> {
    let parts: Vec<&str> = path.split('.').collect();
    if path.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return Err("a path is dotted names, such as `tasks.implement.task`".into());
    }
    let mut segments = Vec::new();
    let mut rest = parts.as_slice();
    if let ["tasks", name, tail @ ..] = rest {
        let place = find_task(document, name).ok_or_else(|| unknown_task(document, name))?;
        segments.extend(place.list);
        segments.push(Segment::Index(place.index));
        rest = tail;
    } else if parts == ["tasks"] {
        return Err("name a task: `tasks.<name>`".into());
    }
    let mut here = get(document, &segments);
    for part in rest {
        let segment = match (here, part.parse::<usize>()) {
            (Some(Value::Sequence(_)), Ok(index)) => Segment::Index(index),
            _ => Segment::Key((*part).to_string()),
        };
        here = here.and_then(|v| step(v, &segment));
        segments.push(segment);
    }
    Ok(segments)
}

fn step<'v>(value: &'v Value, segment: &Segment) -> Option<&'v Value> {
    match segment {
        Segment::Key(name) => value.as_mapping()?.get(key(name)),
        Segment::Index(index) => value.as_sequence()?.get(*index),
    }
}

fn step_mut<'v>(value: &'v mut Value, segment: &Segment) -> Option<&'v mut Value> {
    match segment {
        Segment::Key(name) => value.as_mapping_mut()?.get_mut(key(name)),
        Segment::Index(index) => value.as_sequence_mut()?.get_mut(*index),
    }
}

/// The value at `segments`, if there is one.
pub(crate) fn get<'v>(document: &'v Value, segments: &[Segment]) -> Option<&'v Value> {
    segments.iter().try_fold(document, |v, s| step(v, s))
}

pub(crate) fn get_mut<'v>(document: &'v mut Value, segments: &[Segment]) -> Option<&'v mut Value> {
    segments.iter().try_fold(document, |v, s| step_mut(v, s))
}

/// The keys or indices a value offers, for an error that says what exists.
pub(crate) fn offered(value: Option<&Value>) -> String {
    match value {
        Some(Value::Mapping(map)) => {
            let keys: Vec<&str> = map.keys().filter_map(Value::as_str).collect();
            format!("its keys are: {}", keys.join(", "))
        }
        Some(Value::Sequence(items)) => format!("it is a list of {} items", items.len()),
        Some(_) => "it is a single value".into(),
        None => "it does not exist".into(),
    }
}

/// Sets the value at `segments`, making the maps on the way that are
/// missing. A list index may be one past the end, which appends.
///
/// # Errors
///
/// A step through a value that is not a map or a list, or an index past
/// the end.
pub(crate) fn set(document: &mut Value, segments: &[Segment], value: Value) -> Result<(), String> {
    let Some((last, parents)) = segments.split_last() else {
        *document = value;
        return Ok(());
    };
    let mut here = document;
    for (at, segment) in parents.iter().enumerate() {
        if let (Segment::Key(name), Value::Mapping(map)) = (segment, &mut *here) {
            if !map.contains_key(key(name)) {
                map.insert(key(name), Value::Mapping(Mapping::new()));
            }
        }
        let shown = shown(&segments[..=at]);
        here = step_mut(here, segment).ok_or_else(|| format!("`{shown}` does not exist"))?;
    }
    match (last, here) {
        (Segment::Key(name), Value::Mapping(map)) => {
            map.insert(key(name), value);
            Ok(())
        }
        (Segment::Index(index), Value::Sequence(items)) if *index <= items.len() => {
            if *index == items.len() {
                items.push(value);
            } else {
                items[*index] = value;
            }
            Ok(())
        }
        (Segment::Index(index), Value::Sequence(items)) => Err(format!(
            "index {index} is past the end of a list of {} items",
            items.len()
        )),
        (_, other) => Err(format!(
            "cannot set a key inside a single value ({})",
            offered(Some(other))
        )),
    }
}

/// Removes the value at `segments` and returns it.
///
/// # Errors
///
/// Nothing is there.
pub(crate) fn remove(document: &mut Value, segments: &[Segment]) -> Result<Value, String> {
    let Some((last, parents)) = segments.split_last() else {
        return Err("the whole document cannot be removed".into());
    };
    let parent = get_mut(document, parents).ok_or("it does not exist")?;
    let removed = match (last, &mut *parent) {
        (Segment::Key(name), Value::Mapping(map)) => map.shift_remove(key(name)),
        (Segment::Index(index), Value::Sequence(items)) if *index < items.len() => {
            Some(items.remove(*index))
        }
        _ => None,
    };
    removed.ok_or_else(|| format!("it does not exist ({})", offered(Some(parent))))
}

/// A segment list as the dotted text a person reads.
pub(crate) fn shown(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| match s {
            Segment::Key(name) => name.clone(),
            Segment::Index(index) => index.to_string(),
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// Rewrites every `tasks.<from>` reference in the strings of `value` to
/// `tasks.<to>`: template holes (`{{ tasks.from.output }}`) and the bare
/// paths conditions use (`tasks.from.stop`).
pub(crate) fn rename_references(value: &mut Value, from: &str, to: &str) {
    match value {
        Value::String(text) => *text = rewrite_text(text, from, to),
        Value::Sequence(items) => items
            .iter_mut()
            .for_each(|v| rename_references(v, from, to)),
        Value::Mapping(map) => map
            .iter_mut()
            .for_each(|(_, v)| rename_references(v, from, to)),
        Value::Tagged(tagged) => rename_references(&mut tagged.value, from, to),
        _ => {}
    }
}

fn rewrite_text(text: &str, from: &str, to: &str) -> String {
    let needle = format!("tasks.{from}");
    let identifier = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(&needle) {
        let before = rest[..at].chars().next_back();
        let after = rest[at + needle.len()..].chars().next();
        let whole = !before.is_some_and(identifier)
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
        out.push_str(&rest[..at]);
        out.push_str(if whole { "tasks." } else { "" });
        out.push_str(if whole { to } else { &needle });
        rest = &rest[at + needle.len()..];
    }
    out.push_str(rest);
    out
}
