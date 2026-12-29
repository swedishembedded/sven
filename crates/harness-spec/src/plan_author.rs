// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent write and
// change the plan it follows without weakening the checks a person left in
// it, for its clients. If your team needs expertise in safe, reviewable
// agent plans then you can procure our services by sending an email to
// info@swedishembedded.com.

//! How a conversation's plan is written and changed (SL-SPEC-014 sections
//! 11.1 to 11.3): pure functions over documents, so the model's tool, the
//! host and a test all apply the same rules.
//!
//! * [`compose`] turns the compact document the model writes into a harness
//!   bundle: it adds what a loop in a conversation always has, and refuses a
//!   field without a description (FLD-1), a for-each inside a for-each
//!   (STP-3) and a plan of more than [`MAX_STEPS`] steps (EDT-6).
//! * [`edit_ops`] turns the tool's operations, which name steps by name
//!   (CAP-3), into the engine's edit operations.
//! * [`judge`] decides what an edit may do to the steps that started and to
//!   the protected ones (EDT-1 to EDT-5).
//! * [`protected_by_history`] derives which steps are protected from the
//!   journal's revision entries (EDT-3).
//!
//! Each problem names the argument it is about and what to write instead
//! (CAP-1).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::bundle::HarnessBundle;
use crate::edit::{validate, EditOp};

/// The most steps a plan has; a for-each and its body count as written
/// (EDT-6).
pub const MAX_STEPS: usize = 200;

/// The bound on model turns a plan gets when it names none.
const DEFAULT_MODEL_TURNS: u64 = 500;

/// The keys of a step whose change does not weaken a check it holds (EDT-4):
/// its name and the prose of its prompt. A change to any other key (its
/// command, checks, repairs, bounds, `when` that skips it, or one added later)
/// is taken to weaken the step: an allowlist, so what is not known fails
/// closed.
const SAFE_KEYS: &[&str] = &["name", "task", "description"];

/// Whether `after` weakens the checks `before` holds: any key outside
/// [`SAFE_KEYS`], in either, differs (a body is not part of the step itself).
fn weakens_checks(before: &Value, after: &Value) -> bool {
    let (before, after) = (own(before), own(after));
    let keys = |task: &Value| -> BTreeSet<String> {
        task.as_object()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default()
    };
    keys(&before)
        .union(&keys(&after))
        .filter(|key| !SAFE_KEYS.contains(&key.as_str()))
        .any(|key| before.get(key) != after.get(key))
}

/// A problem with a call: the argument it is about and what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The argument, with its position (`ops[1].after`).
    pub argument: String,
    /// What is wrong and what to write instead.
    pub message: String,
}

impl Problem {
    pub(crate) fn new(argument: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            argument: argument.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.argument, self.message)
    }
}

/// Every problem in one answer, one line each.
#[must_use]
pub fn describe(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| format!("- {p}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn parse(text: &str, argument: &str) -> Result<Value, Problem> {
    serde_yaml::from_str::<serde_yaml::Value>(text)
        .map_err(|e| e.to_string())
        .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
        .map_err(|e| {
            Problem::new(
                argument,
                format!("is not YAML or JSON ({e}); write text that parses"),
            )
        })
}

/// The tasks of a document in order, a for-each's body after it, with the
/// name of the for-each they belong to.
pub(crate) fn tasks(document: &Value) -> Vec<(&str, &Value, Option<&str>)> {
    fn walk<'a>(
        list: &'a [Value],
        parent: Option<&'a str>,
        out: &mut Vec<(&'a str, &'a Value, Option<&'a str>)>,
    ) {
        for task in list {
            let Some(name) = task.get("name").and_then(Value::as_str) else {
                continue;
            };
            out.push((name, task, parent));
            if let Some(body) = task.get("do").and_then(Value::as_array) {
                walk(body, Some(name), out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(list) = document.get("workflow").and_then(Value::as_array) {
        walk(list, None, &mut out);
    }
    out
}

/// A task without its body: what a for-each is by itself.
pub(crate) fn own(task: &Value) -> Value {
    let mut task = task.clone();
    if let Some(map) = task.as_object_mut() {
        map.remove("do");
    }
    task
}

fn is_check_holder(task: &Value) -> bool {
    task.get("command").is_some()
        || task
            .get("verify")
            .is_some_and(|v| v.as_array().is_none_or(|a| !a.is_empty()))
}

/// The document of a loop in a conversation, from the compact one the model
/// writes: `name`, `inputs`, `variables` and `workflow`. Adds
/// `api_version`, `agent.context: conversation` and a bound on model turns
/// when the document names none (CAP-4).
///
/// # Errors
///
/// Every problem found, each with the argument it is about (`document`) and
/// what to write instead.
pub fn compose(text: &str) -> Result<HarnessBundle, Vec<Problem>> {
    let mut document = parse(text, "document").map_err(|p| vec![p])?;
    let Some(map) = document.as_object_mut() else {
        return Err(vec![Problem::new(
            "document",
            "must be a mapping with `name`, `inputs` or `variables`, and `workflow` (the steps)",
        )]);
    };
    map.entry("api_version").or_insert_with(|| Value::from("2"));
    let agent = map
        .entry("agent")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if let Some(agent) = agent.as_object_mut() {
        agent
            .entry("context")
            .or_insert_with(|| Value::from("conversation"));
    }
    // The engine bounds every run; a plan that names no bound gets a roomy one.
    let limits = map
        .entry("execution")
        .or_insert_with(|| Value::Object(serde_json::Map::new()))
        .as_object_mut()
        .map(|e| {
            e.entry("limits")
                .or_insert_with(|| Value::Object(serde_json::Map::new()))
        });
    if let Some(limits) = limits.and_then(Value::as_object_mut) {
        limits
            .entry("model_turns")
            .or_insert_with(|| Value::from(DEFAULT_MODEL_TURNS));
    }
    let mut problems = Vec::new();
    for section in ["inputs", "variables"] {
        for (name, field) in document
            .get(section)
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let described = field
                .get("description")
                .and_then(Value::as_str)
                .is_some_and(|d| !d.trim().is_empty());
            if !described {
                problems.push(Problem::new(
                    format!("document {section}.{name}"),
                    "has no description; give it one sentence that says what the value is and where to find it, \
                     as `{type: string, description: \"...\"}`",
                ));
            }
        }
    }
    let all = tasks(&document);
    for (name, task, parent) in &all {
        if parent.is_some() && task.get("for_each").is_some() {
            problems.push(Problem::new(
                format!("document workflow {name}"),
                "a for-each cannot be inside a for-each; put the inner one after the outer one, or loop over a list that holds both levels",
            ));
        }
    }
    if all.len() > MAX_STEPS {
        problems.push(Problem::new(
            "document workflow",
            format!(
                "has {} steps; a plan has at most {MAX_STEPS}. Write the first steps and add the rest with `edit`",
                all.len()
            ),
        ));
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    let bundle = HarnessBundle {
        document: serde_yaml::to_string(&document)
            .map_err(|e| vec![Problem::new("document", e.to_string())])?,
        ..HarnessBundle::default()
    };
    let found = validate(&bundle);
    if found.is_empty() {
        Ok(bundle)
    } else {
        Err(found
            .into_iter()
            .map(|e| {
                let at = if e.path.is_empty() {
                    "document".to_string()
                } else {
                    format!("document {}", e.path)
                };
                Problem::new(at, e.message)
            })
            .collect())
    }
}

/// The names of the steps of `bundle`'s document, in order.
#[must_use]
pub fn step_names(bundle: &HarnessBundle) -> Vec<String> {
    parse(&bundle.document, "document")
        .map(|d| {
            tasks(&d)
                .into_iter()
                .map(|(n, _, _)| n.to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The definition of step `name` as YAML text, a for-each with its body.
#[must_use]
pub fn step_definition(bundle: &HarnessBundle, name: &str) -> Option<String> {
    let document = parse(&bundle.document, "document").ok()?;
    let task = tasks(&document)
        .into_iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, t, _)| t.clone())?;
    serde_yaml::to_string(&task).ok()
}

/// How many steps `bundle`'s document has, as written.
#[must_use]
pub fn step_count(bundle: &HarnessBundle) -> usize {
    step_names(bundle).len()
}

fn text_arg(op: &Value, key: &str) -> Option<String> {
    op.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn known(names: &BTreeSet<String>) -> String {
    let list: Vec<&str> = names.iter().take(25).map(String::as_str).collect();
    let more = names.len().saturating_sub(25);
    if more > 0 {
        format!("{} and {more} more", list.join(", "))
    } else {
        list.join(", ")
    }
}

/// The engine's edit operations for the tool's `ops` (CAP-3): each names its
/// steps by name. `add` takes the step as text in `with`; `change` takes the
/// keys to set in `with` (a key set to `null` is removed); `move` and `add`
/// place with `after`, `before` or `into`; `remove` takes the step.
///
/// # Errors
///
/// Every problem found, each with the argument it is about.
pub fn edit_ops(ops: &[Value], held: &HarnessBundle) -> Result<Vec<EditOp>, Vec<Problem>> {
    let mut names: BTreeSet<String> = step_names(held).into_iter().collect();
    let mut problems = Vec::new();
    let mut out = Vec::new();
    for (index, op) in ops.iter().enumerate() {
        let arg = |key: &str| format!("ops[{index}].{key}");
        let existing = |key: &str, problems: &mut Vec<Problem>, names: &BTreeSet<String>| {
            let name = text_arg(op, key);
            match &name {
                Some(n) if !names.contains(n) => problems.push(Problem::new(
                    arg(key),
                    format!("no step is named `{n}`; the steps are: {}", known(names)),
                )),
                None => problems.push(Problem::new(arg(key), "is needed here: name a step")),
                Some(_) => {}
            }
            name
        };
        let place = |problems: &mut Vec<Problem>, names: &BTreeSet<String>| {
            let places: Vec<(&str, String)> = ["after", "before", "into"]
                .into_iter()
                .filter_map(|k| text_arg(op, k).map(|v| (k, v)))
                .collect();
            if places.len() > 1 {
                problems.push(Problem::new(
                    arg(places[1].0),
                    "name one place only: `after`, `before` or `into`",
                ));
            }
            for (k, v) in &places {
                if !names.contains(v) {
                    problems.push(Problem::new(
                        arg(k),
                        format!("no step is named `{v}`; the steps are: {}", known(names)),
                    ));
                }
            }
            let pick = |k: &str| places.iter().find(|(p, _)| *p == k).map(|(_, v)| v.clone());
            (pick("before"), pick("after"), pick("into"))
        };
        match op.get("op").and_then(Value::as_str) {
            Some("add") => {
                let Some(with) = text_arg(op, "with") else {
                    problems.push(Problem::new(
                        arg("with"),
                        "is needed for `add`: the step as YAML or JSON text, with its `name` and its `task` or `command`",
                    ));
                    continue;
                };
                let mut task = match parse(&with, &arg("with")) {
                    Ok(t) => t,
                    Err(p) => {
                        problems.push(p);
                        continue;
                    }
                };
                if let (Some(map), Some(name)) = (task.as_object_mut(), text_arg(op, "step")) {
                    map.entry("name").or_insert_with(|| Value::from(name));
                }
                let Some(name) = task.get("name").and_then(Value::as_str).map(str::to_string)
                else {
                    problems.push(Problem::new(
                        arg("step"),
                        "name the new step in `step`, or write its `name` in `with`",
                    ));
                    continue;
                };
                if names.contains(&name) {
                    problems.push(Problem::new(
                        arg("step"),
                        format!("a step named `{name}` exists already; choose another name"),
                    ));
                    continue;
                }
                let (before, after, into) = place(&mut problems, &names);
                names.insert(name);
                out.push(EditOp::Insert {
                    task,
                    before,
                    after,
                    into,
                });
            }
            Some("change") => {
                let Some(step) = existing("step", &mut problems, &names) else {
                    continue;
                };
                let Some(with) = text_arg(op, "with") else {
                    problems.push(Problem::new(
                        arg("with"),
                        "is needed for `change`: the keys to set as YAML or JSON text, for example `task: \"New prompt\"`",
                    ));
                    continue;
                };
                match parse(&with, &arg("with")) {
                    Ok(Value::Object(keys)) if !keys.is_empty() => {
                        for (key, value) in keys {
                            let path = format!("tasks.{step}.{key}");
                            out.push(if value.is_null() {
                                EditOp::Remove { path }
                            } else {
                                EditOp::Set { path, value }
                            });
                        }
                    }
                    Ok(_) => problems.push(Problem::new(
                        arg("with"),
                        "must be a mapping of the keys to change, for example `task: \"New prompt\"`",
                    )),
                    Err(p) => problems.push(p),
                }
            }
            Some("move") => {
                let Some(step) = existing("step", &mut problems, &names) else {
                    continue;
                };
                let (before, after, into) = place(&mut problems, &names);
                if before.is_none() && after.is_none() && into.is_none() {
                    problems.push(Problem::new(
                        arg("after"),
                        "name where the step goes: `after`, `before` or `into`",
                    ));
                }
                out.push(EditOp::Move {
                    task: step,
                    before,
                    after,
                    into,
                });
            }
            Some("remove") => {
                if let Some(step) = existing("step", &mut problems, &names) {
                    names.remove(&step);
                    out.push(EditOp::Remove {
                        path: format!("tasks.{step}"),
                    });
                }
            }
            other => problems.push(Problem::new(
                arg("op"),
                format!(
                    "`{}` is not an operation; use `add`, `change`, `move` or `remove`",
                    other.unwrap_or("")
                ),
            )),
        }
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

/// Who is making an edit, as far as the rules of 11.3 care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// A turn the person started.
    Person,
    /// A turn a loop prompt started: no authority of a person (EDT-5).
    Loop,
}

/// What an edit is judged against.
#[derive(Debug, Clone, Copy)]
pub struct Standing<'a> {
    /// The steps that are protected by history (EDT-3); every check holder
    /// is protected besides.
    pub protected: &'a BTreeSet<String>,
    /// The steps that started in the run, and may not change (EDT-1).
    pub started: &'a BTreeSet<String>,
    pub turn: Turn,
}

/// The outcome of [`judge`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Judgement {
    /// Reasons the edit changes nothing.
    pub refused: Vec<Problem>,
    /// What needs the person's approval before it applies (EDT-4), in words.
    pub needs_approval: Vec<String>,
}

/// Judges the edit that turns `before` into `after`, with `moved` the steps
/// the edit moved (EDT-1 to EDT-6).
#[must_use]
pub fn judge(
    before: &HarnessBundle,
    after: &HarnessBundle,
    moved: &BTreeSet<String>,
    standing: &Standing<'_>,
) -> Judgement {
    let mut verdict = Judgement::default();
    // An edit is judged on both documents; one that cannot be read cannot be
    // judged, so nothing is allowed (never an empty judgement).
    let (old, new) = match (
        parse(&before.document, "document"),
        parse(&after.document, "document"),
    ) {
        (Ok(old), Ok(new)) => (old, new),
        (old, new) => {
            for (which, parsed) in [("before", old), ("after", new)] {
                if let Err(problem) = parsed {
                    verdict.refused.push(Problem::new(
                        "ops",
                        format!(
                            "the plan {which} the edit could not be read, so the edit cannot be judged and nothing changed ({})",
                            problem.message
                        ),
                    ));
                }
            }
            return verdict;
        }
    };
    let new_tasks: BTreeMap<&str, (&Value, Option<&str>)> = tasks(&new)
        .into_iter()
        .map(|(n, t, parent)| (n, (t, parent)))
        .collect();
    if new_tasks.len() > MAX_STEPS {
        verdict.refused.push(Problem::new(
            "ops",
            format!(
                "the plan would have {} steps; a plan has at most {MAX_STEPS}. Remove steps that did not start, or keep the rest for a second loop",
                new_tasks.len()
            ),
        ));
    }
    for (name, task, parent) in tasks(&old) {
        let kept = new_tasks.get(name).map(|(t, _)| *t);
        let removed = kept.is_none();
        let changed = kept.is_some_and(|k| own(k) != own(task));
        // Into or out of a for-each (or another one) is a move too: the
        // for-each's own `when` and source decide whether the step runs.
        let moved = moved.contains(name)
            || new_tasks
                .get(name)
                .is_some_and(|(_, new_parent)| *new_parent != parent);
        if !(removed || changed || moved) {
            continue;
        }
        let what = if removed {
            "remove"
        } else if changed {
            "change"
        } else {
            "move"
        };
        if standing.started.contains(name) {
            verdict.refused.push(Problem::new(
                "ops",
                format!(
                    "step `{name}` has started and cannot be {}; add a step after it, ask for it to run again, or change it when the run has ended",
                    if removed { "removed" } else if changed { "changed" } else { "moved" }
                ),
            ));
            continue;
        }
        if !(standing.protected.contains(name) || is_check_holder(task)) {
            continue;
        }
        let weakens = removed || kept.is_some_and(|n| weakens_checks(task, n));
        if standing.turn == Turn::Loop {
            verdict.refused.push(Problem::new(
                "ops",
                format!(
                    "step `{name}` is protected: this turn was started by the loop's prompt, which cannot {what} a protected step. \
                     Add a step, change your own steps, or report `blocked` so the person decides"
                ),
            ));
        } else if weakens || moved {
            verdict
                .needs_approval
                .push(format!("{what} the step `{name}`"));
        }
    }
    verdict
}

/// One accepted revision, as the journal names it.
#[derive(Debug, Clone, Copy)]
pub struct RevisionFact<'a> {
    pub document: &'a str,
    /// A person made the change.
    pub by_person: bool,
    /// The plan was written from a saved loop or a template.
    pub from_source: bool,
}

/// The steps that are protected by who wrote them (EDT-3): those that came
/// with the saved loop or template the plan started from, and those a person
/// wrote or changed last. Checks and command steps are protected besides,
/// whoever wrote them (see [`judge`]).
#[must_use]
pub fn protected_by_history<'a>(
    history: impl IntoIterator<Item = RevisionFact<'a>>,
) -> BTreeSet<String> {
    let mut protected = BTreeSet::new();
    let mut before = String::new();
    for revision in history {
        protected = protected_after(&before, &protected, revision);
        before = revision.document.to_string();
    }
    protected
}

/// The protected steps after `revision` replaced the document `before`
/// (empty for the first), given the steps protected until then.
#[must_use]
pub fn protected_after(
    before: &str,
    protected: &BTreeSet<String>,
    revision: RevisionFact<'_>,
) -> BTreeSet<String> {
    let steps = |text: &str| -> BTreeMap<String, Value> {
        parse(text, "document")
            .map(|d| {
                tasks(&d)
                    .into_iter()
                    .map(|(n, t, _)| (n.to_string(), own(t)))
                    .collect()
            })
            .unwrap_or_default()
    };
    let (was, now) = (steps(before), steps(revision.document));
    let mut protected: BTreeSet<String> = protected
        .iter()
        .filter(|name| now.contains_key(*name))
        .cloned()
        .collect();
    for (name, task) in &now {
        if was.get(name) == Some(task) {
            continue;
        }
        if revision.by_person || revision.from_source {
            protected.insert(name.clone());
        } else {
            protected.remove(name);
        }
    }
    protected
}

/// The steps that hold checks, or are commands: protected whoever wrote them.
#[must_use]
pub fn check_holders(bundle: &HarnessBundle) -> BTreeSet<String> {
    parse(&bundle.document, "document")
        .map(|d| {
            tasks(&d)
                .into_iter()
                .filter(|(_, t, _)| is_check_holder(t))
                .map(|(n, _, _)| n.to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
