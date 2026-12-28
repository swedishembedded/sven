// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that can be held to a schema while
// they call tools, for its clients. If your team needs expertise in strict
// tool schemas for agents then you can procure our services by sending an
// email to info@swedishembedded.com.

//! The `loop` tool's description and schema. The schema is in the strict
//! subset (TOL-7): every property is required and can be null, so a model
//! served with strict tool schemas cannot send a call that does not fit.

use serde_json::{json, Value};

pub(super) const SUMMARY: &str =
    "Make, read, change, run and save the conversation's loop (a plan of steps with checks).";

pub(super) const DESCRIPTION: &str = "The conversation's loop: a plan of steps with checks. Load the `loops` skill first. \
Actions, with the arguments each uses (give the others as null):\n\
find(query): templates and saved loops by purpose.\n\
read(): the plan, its steps, states and fields; read(name): a saved loop; read(step): one step in full; read(as_yaml): the plan as one document.\n\
write(from | document, fields, replace): make the plan; `document` is YAML or JSON text of name, inputs/variables (each with a description) and workflow.\n\
edit(ops): [{op: add|change|move|remove, step, with, after|before|into}] by step name; `with` is YAML text of the step or of the keys to set.\n\
fill(name, value, source, where): give a field its value.\n\
report(status done|blocked, evidence, obstacle, needs): the verdict of the step a loop prompt asked for.\n\
control(do: start|pause|resume|rerun, step, item): run the plan.\n\
save(name, as_new, template, keep_literals): keep the plan as a saved loop; template drops every filled value and refuses a prompt or command that still holds one.";

fn nullable(kind: &str, description: &str) -> Value {
    json!({"type": [kind, "null"], "description": description})
}

pub(super) fn parameters() -> Value {
    let scalar = json!({"type": ["string", "number", "boolean"]});
    let value = json!({
        "type": ["string", "number", "boolean", "array", "null"],
        "items": scalar,
        "description": "[fill] The value; a list of scalars for a list"
    });
    let op = json!({
        "type": "object",
        "properties": {
            "op": {"type": "string", "enum": ["add", "change", "move", "remove"]},
            "step": nullable("string", "The step's name"),
            "with": nullable("string", "[add] the step as YAML text; [change] the keys to set as YAML text"),
            "after": nullable("string", "Place after this step"),
            "before": nullable("string", "Place before this step"),
            "into": nullable("string", "Place at the end of this for-each's body")
        },
        "required": ["op", "step", "with", "after", "before", "into"],
        "additionalProperties": false
    });
    let field = json!({
        "type": "object",
        "properties": {
            "name": {"type": "string"},
            "value": {"type": ["string", "number", "boolean", "array"], "items": scalar}
        },
        "required": ["name", "value"],
        "additionalProperties": false
    });
    json!({
        "type": "object",
        "properties": {
            "action": {"type": "string", "enum": ["find", "read", "write", "edit", "fill", "report", "control", "save"]},
            "query": nullable("string", "[find] What the loop is for"),
            "name": nullable("string", "[read] a saved loop; [fill] the field; [save] the loop's name"),
            "step": nullable("string", "[read, control] a step"),
            "from": nullable("string", "[write] a saved loop or template"),
            "document": nullable("string", "[write] the compact document"),
            "replace": nullable("boolean", "[write] replace a plan that has not run"),
            "fields": {"type": ["array", "null"], "items": field, "description": "[write] values of the plan's inputs"},
            "ops": {"type": ["array", "null"], "items": op, "description": "[edit] the operations, in order"},
            "value": value,
            "source": {"type": ["string", "null"], "enum": ["model", "command", null], "description": "[fill] who found it"},
            "where": nullable("string", "[fill] where you found the value"),
            "status": {"type": ["string", "null"], "enum": ["done", "blocked", null], "description": "[report]"},
            "evidence": nullable("string", "[report] what shows the step is done"),
            "obstacle": nullable("string", "[report] what a person must do"),
            "needs": {"type": ["array", "null"], "items": {"type": "string"}, "description": "[report] fields you found no value for"},
            "do": {"type": ["string", "null"], "enum": ["start", "pause", "resume", "rerun", null], "description": "[control]"},
            "item": nullable("string", "[control rerun] one item of a for-each"),
            "as_new": nullable("boolean", "[save] keep as a new loop, not a revision of its source"),
            "template": nullable("boolean", "[save] keep as a template: no filled value, generic prompts"),
            "keep_literals": nullable("boolean", "[save template] the person wants a literal that equals a filled value kept"),
            "as_yaml": nullable("boolean", "[read] the plan as one harness document, filled inputs as values")
        },
        "required": ["action", "query", "name", "step", "from", "document", "replace", "fields", "ops", "value",
                     "source", "where", "status", "evidence", "obstacle", "needs", "do", "item", "as_new", "template",
                     "keep_literals", "as_yaml"],
        "additionalProperties": false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec TOL-7: a model served with strict tool schemas gets the tool
    /// strictly, so the schema is in the strict subset.
    #[test]
    fn the_schema_is_in_the_strict_subset() {
        assert!(sven_model::is_strict_subset(&parameters()));
    }

    #[test]
    fn the_schema_names_every_argument_of_the_eight_actions() {
        let schema = parameters();
        let properties = schema["properties"].as_object().unwrap();
        for key in [
            "query",
            "name",
            "step",
            "from",
            "document",
            "replace",
            "fields",
            "ops",
            "value",
            "source",
            "where",
            "status",
            "evidence",
            "obstacle",
            "needs",
            "do",
            "item",
            "as_new",
            "template",
            "keep_literals",
            "as_yaml",
        ] {
            assert!(properties.contains_key(key), "{key}");
        }
        assert_eq!(
            schema["properties"]["action"]["enum"]
                .as_array()
                .unwrap()
                .len(),
            8
        );
    }
}
