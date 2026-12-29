// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for handing a proven agent process
// on as one document or as a reusable template, for its clients. If your team
// needs expertise in portable agent workflows then you can procure our
// services by sending an email to info@swedishembedded.com.

//! A plan as a document to copy (SL-SPEC-014 SAV-6) and as a template
//! (SAV-7, SAV-8): pure functions over the plan's document and the values
//! its fields hold.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::bundle::HarnessBundle;
use crate::edit::validate;
use crate::plan_author::{parse, tasks, Problem};

/// The plan's document as one harness v2 document with every filled input
/// written as that input's value (SAV-6): what a person copies, and what
/// `sven harness run` runs without asking. A field without a value stays a
/// declared input. Only inputs take a value in the document; a variable is
/// found during a run.
///
/// # Errors
///
/// Every problem: a plan that carries imports or a package (it is not one
/// document), a value its input refuses, or a result that does not compile.
pub fn loop_yaml(
    bundle: &HarnessBundle,
    fills: &BTreeMap<String, Value>,
) -> Result<String, Vec<Problem>> {
    if !bundle.imports.is_empty() || !bundle.resources.is_empty() {
        return Err(vec![Problem::new(
            "plan",
            "imports other files or carries a package, so it is not one document; copy the package from its directory",
        )]);
    }
    let mut document = parse(&bundle.document, "document").map_err(|p| vec![p])?;
    set_defaults(&mut document, fills);
    let text = crate::edit::header_of(&bundle.document)
        + &serde_yaml::to_string(&document)
            .map_err(|e| vec![Problem::new("document", e.to_string())])?;
    let copy = HarnessBundle {
        document: text.clone(),
        ..HarnessBundle::default()
    };
    let found = validate(&copy);
    if found.is_empty() {
        Ok(text)
    } else {
        Err(found
            .into_iter()
            .map(|e| {
                Problem::new(
                    format!("document {}", e.path).trim_end().to_string(),
                    e.message,
                )
            })
            .collect())
    }
}

/// Writes each filled value as the default of the input it fills.
fn set_defaults(document: &mut Value, fills: &BTreeMap<String, Value>) {
    let Some(inputs) = document.get_mut("inputs").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, value) in fills {
        let Some(input) = inputs.get_mut(name) else {
            continue;
        };
        match input {
            Value::Object(map) => {
                map.insert("default".into(), value.clone());
            }
            Value::String(ty) => {
                let declared = serde_json::json!({"type": ty.clone(), "default": value});
                *input = declared;
            }
            _ => {}
        }
    }
}

/// One piece of text in the document, with where it is: the step that holds
/// it, or its path in the document outside any step.
struct Leaf {
    place: String,
    text: String,
    /// A number or a boolean in the document: it matches a literal only when
    /// it is that literal, not when it merely contains its digits.
    exact: bool,
}

/// Every piece of text of the document that could hold a filled value: each
/// string, each object key, and each number and boolean, except the value of
/// a `name`. A piece inside a step is placed at that step (the innermost one
/// of a for-each's body); any other is placed at its path (`description`,
/// `inputs.topic.description`, `agent.system`, a variable's `default`).
fn leaves(value: &Value, path: &mut Vec<String>, step: Option<&str>, out: &mut Vec<Leaf>) {
    fn add(out: &mut Vec<Leaf>, place: String, text: String, exact: bool) {
        out.push(Leaf { place, text, exact });
    }
    let place = |path: &[String]| step.map_or_else(|| path.join("."), str::to_string);
    match value {
        Value::String(text) => add(out, place(path), text.clone(), false),
        Value::Number(number) => add(out, place(path), number.to_string(), true),
        Value::Bool(flag) => add(out, place(path), flag.to_string(), true),
        Value::Array(items) => {
            // The items of `workflow` and of a `do` are steps, named by
            // their `name`.
            let of_steps = matches!(path.last().map(String::as_str), Some("workflow" | "do"));
            for (index, item) in items.iter().enumerate() {
                let own = if of_steps {
                    item.get("name").and_then(Value::as_str)
                } else {
                    None
                };
                path.push(index.to_string());
                leaves(item, path, own.or(step), out);
                path.pop();
            }
        }
        Value::Object(map) => {
            for (key, child) in map {
                if key == "name" && child.is_string() {
                    continue;
                }
                path.push(key.clone());
                add(out, place(path), key.clone(), false);
                leaves(child, path, step, out);
                path.pop();
            }
        }
        Value::Null => {}
    }
}

/// The literals a filled value stands for: its text, or the text of each
/// scalar in a list. Numbers and booleans count as the text they are written
/// as. A short literal is too common to mean the value.
fn literals(value: &Value) -> Vec<String> {
    let mut found = Vec::new();
    match value {
        Value::String(s) => found.push(s.clone()),
        Value::Number(n) => found.push(n.to_string()),
        Value::Bool(b) => found.push(b.to_string()),
        Value::Array(items) => {
            for item in items {
                found.extend(literals(item));
            }
        }
        _ => {}
    }
    found.retain(|l| l.chars().count() >= MIN_LITERAL);
    found
}

/// The shortest literal that is taken for a filled value (SAV-7).
const MIN_LITERAL: usize = 3;

/// A literal that the document still holds although it is the value of a
/// field (SAV-7 rule 2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Leftover {
    /// Where it is: the task that holds it, or the path in the document of
    /// anything outside a task (`description`, `inputs.topic.description`,
    /// `agent.system`).
    pub step: String,
    /// The field whose value it is.
    pub field: String,
    pub literal: String,
}

/// Removes each input default that came from a fill (it equals the filled
/// value): a template keeps the declaration and not the value.
fn drop_fill_defaults(document: &mut Value, fills: &BTreeMap<String, Value>) {
    let Some(inputs) = document.get_mut("inputs").and_then(Value::as_object_mut) else {
        return;
    };
    for (name, value) in fills {
        if let Some(Value::Object(input)) = inputs.get_mut(name) {
            if input.get("default") == Some(value) {
                input.remove("default");
            }
        }
    }
}

fn leftovers_in(document: &Value, fills: &BTreeMap<String, Value>) -> Vec<Leftover> {
    let (mut all, mut found) = (Vec::new(), Vec::new());
    leaves(document, &mut Vec::new(), None, &mut all);
    for (field, value) in fills {
        for literal in literals(value) {
            for leaf in &all {
                let holds = if leaf.exact {
                    leaf.text == literal
                } else {
                    leaf.text.contains(&literal)
                };
                let leftover = Leftover {
                    step: leaf.place.clone(),
                    field: field.clone(),
                    literal: literal.clone(),
                };
                if holds && !found.contains(&leftover) {
                    found.push(leftover);
                }
            }
        }
    }
    found
}

/// Every literal that equals a filled value anywhere in the document except
/// the names (a prompt, command or check, a description, an enum, a default,
/// the agent's system text, an object key), each with where it is: what a
/// template is refused for, and what "Make generic" is asked to replace. An
/// input default that is the filled value itself is the value, not a leftover.
///
/// # Errors
///
/// The plan's document does not parse.
pub fn leftover_literals(
    bundle: &HarnessBundle,
    fills: &BTreeMap<String, Value>,
) -> Result<Vec<Leftover>, Problem> {
    let mut document = parse(&bundle.document, "document")?;
    drop_fill_defaults(&mut document, fills);
    Ok(leftovers_in(&document, fills))
}

/// The plan as a template (SAV-7): no value filled. An input keeps its
/// declaration, type, description and default; a default that came from a
/// fill (it equals the filled value) is dropped. It is refused while a step's
/// prompt, command or check still holds a literal that equals a filled value,
/// each named with its step, unless `keep_literals` says the person wants it.
/// The template carries the document only: no journal text, file content or
/// evidence.
///
/// # Errors
///
/// Each literal that is still in a step, or a result that does not compile.
pub fn template_of(
    bundle: &HarnessBundle,
    fills: &BTreeMap<String, Value>,
    keep_literals: bool,
) -> Result<HarnessBundle, Vec<Problem>> {
    // Imported files and a package's resources are text this check does not
    // read, so a template of such a plan could carry a value unseen.
    if !bundle.imports.is_empty() || !bundle.resources.is_empty() {
        return Err(vec![Problem::new(
            "plan",
            "imports other files or carries a package, so it cannot be checked for filled values and is not saved as a template; make a template of a plan that is one document",
        )]);
    }
    let mut document = parse(&bundle.document, "document").map_err(|p| vec![p])?;
    drop_fill_defaults(&mut document, fills);
    if !keep_literals {
        let steps: Vec<String> = tasks(&document)
            .into_iter()
            .map(|(name, _, _)| name.to_string())
            .collect();
        let problems: Vec<Problem> = leftovers_in(&document, fills)
            .into_iter()
            .map(|Leftover { step, field, literal }| {
                Problem::new(
                    if steps.contains(&step) {
                        format!("step `{step}`")
                    } else {
                        format!("`{step}` of the document")
                    },
                    format!(
                        "holds the literal `{literal}`, the value of `{field}`; make it generic: name the input in the prompt ({{{{ inputs.{field} }}}}), or say the literal is to stay"
                    ),
                )
            })
            .collect();
        if !problems.is_empty() {
            return Err(problems);
        }
    }
    let template = HarnessBundle {
        document: crate::edit::header_of(&bundle.document)
            + &serde_yaml::to_string(&document)
                .map_err(|e| vec![Problem::new("document", e.to_string())])?,
        ..bundle.clone()
    };
    let found = validate(&template);
    if found.is_empty() {
        Ok(template)
    } else {
        Err(found
            .into_iter()
            .map(|e| Problem::new("document", format!("{} {}", e.path, e.message)))
            .collect())
    }
}
