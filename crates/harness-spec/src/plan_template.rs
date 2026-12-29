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

/// The text of every scalar string in `value` that a prompt, a command or a
/// check holds.
fn string_leaves<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(items) => items.iter().for_each(|v| string_leaves(v, out)),
        Value::Object(map) => map
            .iter()
            .filter(|(key, _)| key.as_str() != "name")
            .for_each(|(_, v)| string_leaves(v, out)),
        _ => {}
    }
}

/// The literals a filled value stands for: its text, or the text of each
/// scalar string in a list. A short literal is too common to mean the value.
fn literals(value: &Value) -> Vec<String> {
    let mut found = Vec::new();
    match value {
        Value::String(s) => found.push(s.clone()),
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

/// A literal that a step still holds although it is the value of a field
/// (SAV-7 rule 2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Leftover {
    /// The task that holds it.
    pub step: String,
    /// The field whose value it is.
    pub field: String,
    pub literal: String,
}

/// Every literal that equals a filled value in the prompt, command or check
/// of a task, each with its step: what a template is refused for, and what
/// "Make generic" is asked to replace.
///
/// # Errors
///
/// The plan's document does not parse.
pub fn leftover_literals(
    bundle: &HarnessBundle,
    fills: &BTreeMap<String, Value>,
) -> Result<Vec<Leftover>, Problem> {
    let document = parse(&bundle.document, "document")?;
    let mut found = Vec::new();
    for (step, task, _) in tasks(&document) {
        let mut leaves = Vec::new();
        string_leaves(task, &mut leaves);
        for (field, value) in fills {
            for literal in literals(value) {
                if leaves.iter().any(|leaf| leaf.contains(&literal)) {
                    found.push(Leftover {
                        step: step.to_string(),
                        field: field.clone(),
                        literal,
                    });
                }
            }
        }
    }
    Ok(found)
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
    let mut document = parse(&bundle.document, "document").map_err(|p| vec![p])?;
    if !keep_literals {
        let problems: Vec<Problem> = leftover_literals(bundle, fills)
            .map_err(|p| vec![p])?
            .into_iter()
            .map(|Leftover { step, field, literal }| {
                Problem::new(
                    format!("step `{step}`"),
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
    if let Some(inputs) = document.get_mut("inputs").and_then(Value::as_object_mut) {
        for (name, value) in fills {
            if let Some(Value::Object(input)) = inputs.get_mut(name) {
                if input.get("default") == Some(value) {
                    input.remove("default");
                }
            }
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
