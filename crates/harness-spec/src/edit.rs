// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Editing a harness document by key path.
//!
//! [`apply_edits`] takes a revision (the main document and what it imports)
//! and an ordered list of [`EditOp`]s and answers either the new main
//! document with its digests and a summary of what changed, or every error
//! with its path. It is pure: the caller owns storage, so the same function
//! serves a file in a workspace, a server's loop store and a live shared
//! document. The operations name tasks by their stable id and keys by path,
//! never by line or position, so each is meaningful on its own and serializes
//! as plain JSON.
//!
//! An edit is atomic. Every operation is tried in order on a copy; one that
//! cannot apply is reported (with its index and path) and the others still
//! run, so one answer names every mistake. If all apply, the result is
//! compiled with the revision's imports; every problem the compiler finds
//! comes back, each with the task or gate it names as the path (a document
//! that does not parse is not validated further). Only a result that
//! compiles is returned.
//!
//! What is kept: the order of every map's keys, every value no operation
//! touched, and the comment lines at the top of the document. What is not:
//! other comments and flow style (`{ a: 1 }` comes back as a block); the YAML
//! is written again by the serializer.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in letting agents and people
//! change running agent programs safely then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::bundle::HarnessBundle;
use crate::edit_path::{self as path, Segment};

/// One change to a harness document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditOp {
    /// Set the value at `path`, creating missing maps on the way
    /// (`tasks.implement.repair.attempts`). A list index may be one past the
    /// end, which appends.
    Set {
        /// Where: `tasks.<name>.<key>...` or `<top-level key>...`.
        path: String,
        /// The new value.
        value: serde_json::Value,
    },
    /// Remove the key or list item at `path`; `tasks.<name>` removes the task.
    Remove {
        /// Where.
        path: String,
    },
    /// Insert a new task. With `before` or `after` (a task's name) it goes
    /// next to that task in its list; with `into` (a loop task's name) at the
    /// end of that loop's `do:` body; with none at the end of `workflow`.
    Insert {
        /// The task, with its `name`.
        task: serde_json::Value,
        /// Insert before this task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        /// Insert after this task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        /// Append to this loop task's `do:` body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        into: Option<String>,
    },
    /// Move a task, placed as for `insert`.
    Move {
        /// The task's name.
        task: String,
        /// Move before this task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        /// Move after this task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<String>,
        /// Move to the end of this loop task's `do:` body.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        into: Option<String>,
    },
    /// Rename a task; every `tasks.<old>` reference in the document follows.
    Rename {
        /// The task's name.
        task: String,
        /// Its new name.
        to: String,
    },
}

/// A problem with an edit, where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EditError {
    /// The index of the operation that could not apply; absent for a
    /// problem the compiler found in the result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<usize>,
    /// The path the problem is at (`tasks.implement.verify`); empty for the
    /// document as a whole.
    pub path: String,
    /// What is wrong and what may be written instead.
    pub message: String,
}

/// Why an edit changed nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "refused", rename_all = "snake_case")]
pub enum EditRefusal {
    /// The edit names a base revision that is not the current one.
    Stale {
        /// The current revision digest, to apply the edit to again.
        current: String,
    },
    /// An operation could not apply, or the result does not compile.
    Invalid {
        /// Every problem found.
        errors: Vec<EditError>,
    },
}

/// What an edit changed, by task id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EditSummary {
    /// Tasks that are new.
    pub added: Vec<String>,
    /// Tasks that are gone.
    pub removed: Vec<String>,
    /// Tasks whose definition digest changed.
    pub changed: Vec<String>,
    /// Tasks renamed, old name to new.
    pub renamed: Vec<(String, String)>,
    /// Top-level keys other than `workflow` whose value changed.
    pub keys_changed: Vec<String>,
}

/// An edit that applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Edited {
    /// The new main document.
    pub document: String,
    /// The digest of its compiled plan.
    pub plan_digest: String,
    /// Its revision digest (see [`revision_digest`]).
    pub revision_digest: String,
    /// What changed.
    pub summary: EditSummary,
    /// The summary in one line, for a person or a model.
    pub text: String,
}

/// The digest that names a revision: its bundle digest when it compiles,
/// else the digest of its main document's text (a document that does not
/// compile has no plan to take a bundle digest over).
#[must_use]
pub fn revision_digest(bundle: &HarnessBundle) -> String {
    if bundle.compile().is_ok() {
        return bundle.digest();
    }
    let mut hasher = Sha256::new();
    hasher.update("harness-text/1\n");
    hasher.update(&bundle.document);
    format!("{:x}", hasher.finalize())
}

/// Applies `ops` to the main document of `bundle`.
///
/// # Errors
///
/// [`EditRefusal::Stale`] when `base` is given and is not
/// [`revision_digest`] of `bundle`; [`EditRefusal::Invalid`] with every
/// operation that could not apply, or with the compiler's error when the
/// result does not compile.
pub fn apply_edits(
    bundle: &HarnessBundle,
    ops: &[EditOp],
    base: Option<&str>,
) -> Result<Edited, EditRefusal> {
    if let Some(base) = base {
        let current = revision_digest(bundle);
        if base != current {
            return Err(EditRefusal::Stale { current });
        }
    }
    let invalid = |errors| EditRefusal::Invalid { errors };
    let before: serde_yaml::Value = serde_yaml::from_str(&bundle.document).map_err(|e| {
        invalid(vec![EditError {
            op: None,
            path: String::new(),
            message: format!("the document is not YAML: {e}"),
        }])
    })?;
    let mut document = before.clone();
    let mut errors = Vec::new();
    let mut renamed = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        match apply(&mut document, op) {
            Ok(()) => {
                if let EditOp::Rename { task, to } = op {
                    renamed.push((task.clone(), to.clone()));
                }
            }
            Err((at, message)) => errors.push(EditError {
                op: Some(index),
                path: at,
                message,
            }),
        }
    }
    if !errors.is_empty() {
        return Err(invalid(errors));
    }
    let text = header_of(&bundle.document)
        + &serde_yaml::to_string(&document).map_err(|e| {
            invalid(vec![EditError {
                op: None,
                path: String::new(),
                message: e.to_string(),
            }])
        })?;
    let edited = HarnessBundle {
        document: text.clone(),
        ..bundle.clone()
    };
    let compiled = edited.compile().map_err(|e| {
        invalid(
            e.problems()
                .into_iter()
                .map(|problem| compiler_error(&problem.to_string()))
                .collect(),
        )
    })?;
    let old_digests = bundle
        .compile()
        .map(|c| c.plan.task_digests)
        .unwrap_or_default();
    let summary = summarize(
        &before,
        &document,
        &old_digests,
        &compiled.plan.task_digests,
        renamed,
    );
    Ok(Edited {
        text: describe(&summary, &compiled.plan.digest),
        document: text,
        plan_digest: compiled.plan.digest,
        revision_digest: compiled.digest,
        summary,
    })
}

/// The value at `path` of `document` as JSON, or the whole document.
///
/// # Errors
///
/// A document that is not YAML, or a path that leads nowhere, with what
/// exists there instead.
pub fn read_part(document: &str, at: Option<&str>) -> Result<serde_json::Value, EditError> {
    let error = |at: &str, message: String| EditError {
        op: None,
        path: at.to_string(),
        message,
    };
    let value: serde_yaml::Value = serde_yaml::from_str(document)
        .map_err(|e| error("", format!("the document is not YAML: {e}")))?;
    let part = match at {
        None => &value,
        Some(at) => {
            let segments = path::resolve(&value, at).map_err(|m| error(at, m))?;
            path::get(&value, &segments).ok_or_else(|| {
                let parent = path::get(&value, &segments[..segments.len() - 1]);
                error(at, format!("nothing is there; {}", path::offered(parent)))
            })?
        }
    };
    serde_json::to_value(part).map_err(|e| error(at.unwrap_or(""), e.to_string()))
}

/// What is wrong with `bundle` as a revision, each problem with its path:
/// empty when it compiles. The compiler reports the first problem it finds,
/// with the task or gate it names as the path, as [`apply_edits`] does.
#[must_use]
pub fn validate(bundle: &HarnessBundle) -> Vec<EditError> {
    match bundle.compile() {
        Ok(_) => Vec::new(),
        Err(e) => vec![compiler_error(&e.to_string())],
    }
}

/// The comment lines (and blank lines between them) the document opens
/// with, which the serializer would drop; an edit writes them back first.
#[must_use]
pub fn header_of(text: &str) -> String {
    let mut header = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !(trimmed.is_empty() || trimmed.starts_with('#')) {
            break;
        }
        header.push_str(line);
        header.push('\n');
    }
    header
}

type OpError = (String, String);

fn apply(document: &mut serde_yaml::Value, op: &EditOp) -> Result<(), OpError> {
    match op {
        EditOp::Set { path: at, value } => {
            let segments = path::resolve(document, at).map_err(|m| (at.clone(), m))?;
            refuse_name_change(at, &segments)?;
            let value = yaml(value).map_err(|m| (at.clone(), m))?;
            if is_task(&segments) {
                return Err((
                    at.clone(),
                    "a whole task is replaced by `remove` and `insert`; set its keys instead"
                        .into(),
                ));
            }
            path::set(document, &segments, value).map_err(|m| (at.clone(), m))
        }
        EditOp::Remove { path: at } => {
            let segments = path::resolve(document, at).map_err(|m| (at.clone(), m))?;
            refuse_name_change(at, &segments)?;
            path::remove(document, &segments)
                .map(drop)
                .map_err(|m| (at.clone(), m))
        }
        EditOp::Insert {
            task,
            before,
            after,
            into,
        } => {
            let name = task.get("name").and_then(serde_json::Value::as_str);
            let at = format!("tasks.{}", name.unwrap_or_default());
            let Some(name) = name.filter(|_| task.is_object()) else {
                return Err((
                    "tasks".into(),
                    "an inserted task is a map with a `name`".into(),
                ));
            };
            if path::find_task(document, name).is_some() {
                return Err((at, format!("a task named `{name}` exists already")));
            }
            let task = yaml(task).map_err(|m| (at.clone(), m))?;
            place(document, task, before, after, into)
        }
        EditOp::Move {
            task,
            before,
            after,
            into,
        } => {
            let at = format!("tasks.{task}");
            let found = path::find_task(document, task)
                .ok_or_else(|| (at.clone(), path::unknown_task(document, task)))?;
            if into.as_deref() == Some(task.as_str()) {
                return Err((at, "a task cannot be moved into itself".into()));
            }
            let mut trial = document.clone();
            let mut segments = found.list;
            segments.push(Segment::Index(found.index));
            let value = path::remove(&mut trial, &segments).map_err(|m| (at.clone(), m))?;
            place(&mut trial, value, before, after, into)?;
            *document = trial;
            Ok(())
        }
        EditOp::Rename { task, to } => {
            let at = format!("tasks.{task}");
            let found = path::find_task(document, task)
                .ok_or_else(|| (at.clone(), path::unknown_task(document, task)))?;
            if path::find_task(document, to).is_some() {
                return Err((at, format!("a task named `{to}` exists already")));
            }
            let mut segments = found.list;
            segments.extend([Segment::Index(found.index), Segment::Key("name".into())]);
            path::set(document, &segments, serde_yaml::Value::String(to.clone()))
                .map_err(|m| (at.clone(), m))?;
            path::rename_references(document, task, to);
            Ok(())
        }
    }
}

/// Whether `segments` lead to a whole task (a list item of `workflow` or
/// of a `do:` body).
fn is_task(segments: &[Segment]) -> bool {
    matches!(segments, [.., Segment::Key(list), Segment::Index(_)] if list == "workflow" || list == "do")
        && segments.first() == Some(&Segment::Key("workflow".into()))
}

/// A task's name is its id: it changes only by `rename`, which carries the
/// references along.
fn refuse_name_change(at: &str, segments: &[Segment]) -> Result<(), OpError> {
    match segments.split_last() {
        Some((Segment::Key(last), parent)) if last == "name" && is_task(parent) => Err((
            at.to_string(),
            "a task's name is its id: change it with `rename`, which updates the references".into(),
        )),
        _ => Ok(()),
    }
}

/// Puts `task` where `before`, `after` or `into` say.
fn place(
    document: &mut serde_yaml::Value,
    task: serde_yaml::Value,
    before: &Option<String>,
    after: &Option<String>,
    into: &Option<String>,
) -> Result<(), OpError> {
    let anchors = [before, after, into].iter().filter(|a| a.is_some()).count();
    if anchors > 1 {
        return Err((
            "tasks".into(),
            "give at most one of `before`, `after` and `into`".into(),
        ));
    }
    let (list, index) = match (before, after, into) {
        (Some(anchor), _, _) | (_, Some(anchor), _) => {
            let found = path::find_task(document, anchor).ok_or_else(|| {
                (
                    format!("tasks.{anchor}"),
                    path::unknown_task(document, anchor),
                )
            })?;
            let offset = usize::from(after.is_some());
            (found.list, found.index + offset)
        }
        (_, _, Some(owner)) => {
            let found = path::find_task(document, owner).ok_or_else(|| {
                (
                    format!("tasks.{owner}"),
                    path::unknown_task(document, owner),
                )
            })?;
            let mut list = found.list;
            list.extend([Segment::Index(found.index), Segment::Key("do".into())]);
            let length = path::get(document, &list)
                .and_then(serde_yaml::Value::as_sequence)
                .map_or(0, Vec::len);
            if length == 0 {
                path::set(document, &list, serde_yaml::Value::Sequence(Vec::new()))
                    .map_err(|m| (format!("tasks.{owner}.do"), m))?;
            }
            (list, length)
        }
        _ => {
            let list = vec![Segment::Key("workflow".into())];
            let length = path::get(document, &list)
                .and_then(serde_yaml::Value::as_sequence)
                .map_or(0, Vec::len);
            (list, length)
        }
    };
    match path::get_mut(document, &list) {
        Some(serde_yaml::Value::Sequence(items)) => {
            items.insert(index, task);
            Ok(())
        }
        _ => Err((
            path::shown(&list),
            "this is not a list of tasks".to_string(),
        )),
    }
}

fn yaml(value: &serde_json::Value) -> Result<serde_yaml::Value, String> {
    serde_yaml::to_value(value).map_err(|e| e.to_string())
}

/// The path a compiler message names: `task `x`` or `gate `g``, else the
/// document.
fn compiler_error(message: &str) -> EditError {
    let named = |word: &str| {
        let start = message.find(&format!("{word} `"))? + word.len() + 2;
        let end = message[start..].find('`')? + start;
        Some(message[start..end].to_string())
    };
    let path = named("task")
        .map(|t| format!("tasks.{t}"))
        .or_else(|| named("gate").map(|g| format!("gates.{g}")))
        .unwrap_or_default();
    EditError {
        op: None,
        path,
        message: message.to_string(),
    }
}

fn summarize(
    before: &serde_yaml::Value,
    after: &serde_yaml::Value,
    old: &BTreeMap<String, String>,
    new: &BTreeMap<String, String>,
    renamed: Vec<(String, String)>,
) -> EditSummary {
    let old_names: BTreeSet<String> = path::task_names(before).into_iter().collect();
    let new_names: BTreeSet<String> = path::task_names(after).into_iter().collect();
    let mut renamed = renamed;
    // A chain of renames (a -> b, b -> c) is one rename, a -> c, and a task
    // renamed back is no rename at all.
    let mut chained: Vec<(String, String)> = Vec::new();
    for (from, to) in renamed.drain(..) {
        match chained.iter_mut().find(|(_, last)| *last == from) {
            Some(link) => link.1 = to,
            None => chained.push((from, to)),
        }
    }
    chained.retain(|(from, to)| from != to);
    let renamed_from: BTreeSet<&String> = chained.iter().map(|(f, _)| f).collect();
    let renamed_to: BTreeSet<&String> = chained.iter().map(|(_, t)| t).collect();
    let keys = |doc: &serde_yaml::Value| -> BTreeMap<String, serde_yaml::Value> {
        doc.as_mapping()
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| Some((k.as_str()?.to_string(), v.clone())))
            .filter(|(k, _)| k != "workflow")
            .collect()
    };
    let (old_keys, new_keys) = (keys(before), keys(after));
    let all_keys: BTreeSet<&String> = old_keys.keys().chain(new_keys.keys()).collect();
    EditSummary {
        added: new_names
            .difference(&old_names)
            .filter(|n| !renamed_to.contains(n))
            .cloned()
            .collect(),
        removed: old_names
            .difference(&new_names)
            .filter(|n| !renamed_from.contains(n))
            .cloned()
            .collect(),
        changed: new_names
            .intersection(&old_names)
            .filter(|n| old.get(*n) != new.get(*n))
            .cloned()
            .collect(),
        renamed: chained,
        keys_changed: all_keys
            .into_iter()
            .filter(|k| old_keys.get(*k) != new_keys.get(*k))
            .cloned()
            .collect(),
    }
}

fn describe(summary: &EditSummary, plan_digest: &str) -> String {
    let mut parts = Vec::new();
    for (word, names) in [
        ("added", &summary.added),
        ("removed", &summary.removed),
        ("changed", &summary.changed),
    ] {
        if !names.is_empty() {
            parts.push(format!("{word} {}", names.join(", ")));
        }
    }
    if !summary.renamed.is_empty() {
        let pairs: Vec<String> = summary
            .renamed
            .iter()
            .map(|(from, to)| format!("{from} -> {to}"))
            .collect();
        parts.push(format!("renamed {}", pairs.join(", ")));
    }
    if !summary.keys_changed.is_empty() {
        parts.push(format!("keys changed: {}", summary.keys_changed.join(", ")));
    }
    if parts.is_empty() {
        parts.push("no task changed".into());
    }
    format!(
        "{}; plan {}",
        parts.join("; "),
        &plan_digest[..plan_digest.len().min(12)]
    )
}
