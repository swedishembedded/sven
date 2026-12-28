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

pub(super) const DESCRIPTION: &str = "The conversation's loop: a plan of steps with checks (the `loops` skill says how). Give unused arguments as null. \
find(query); read(name | step | as_yaml); write(from | document, fields, replace); edit(ops by step name); \
fill(name, value, where); report(status, evidence, obstacle, needs); control(do, step); save(name, as_new, template).";

fn nullable(kind: &str, description: &str) -> Value {
    if description.is_empty() {
        json!({"type": [kind, "null"]})
    } else {
        json!({"type": [kind, "null"], "description": description})
    }
}

pub(super) fn parameters() -> Value {
    let scalar = json!({"type": ["string", "number", "boolean"]});
    let value = json!({
        "type": ["string", "number", "boolean", "array", "null"],
        "items": scalar,
        "description": "[fill]"
    });
    let op = json!({
        "type": "object",
        "properties": {
            "op": {"type": "string", "enum": ["add", "change", "move", "remove"]},
            "step": nullable("string", ""),
            "with": nullable("string", "YAML text of the step, or of the keys to set"),
            "after": nullable("string", ""),
            "before": nullable("string", ""),
            "into": nullable("string", "")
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
            "query": nullable("string", ""),
            "name": nullable("string", "loop or field"),
            "step": nullable("string", ""),
            "from": nullable("string", ""),
            "document": nullable("string", "YAML or JSON text"),
            "replace": nullable("boolean", ""),
            "fields": {"type": ["array", "null"], "items": field},
            "ops": {"type": ["array", "null"], "items": op},
            "value": value,
            "source": {"type": ["string", "null"], "enum": ["model", "command", null]},
            "where": nullable("string", ""),
            "status": {"type": ["string", "null"], "enum": ["done", "blocked", null]},
            "evidence": nullable("string", ""),
            "obstacle": nullable("string", ""),
            "needs": {"type": ["array", "null"], "items": {"type": "string"}},
            "do": {"type": ["string", "null"], "enum": ["start", "pause", "resume", "rerun", null]},
            "item": nullable("string", ""),
            "as_new": nullable("boolean", ""),
            "template": nullable("boolean", ""),
            "keep_literals": nullable("boolean", ""),
            "as_yaml": nullable("boolean", "")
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
