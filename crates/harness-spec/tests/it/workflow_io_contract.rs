// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: an input is required unless it has a `default` or says
//! `required: false`; a `json` input or output may name the JSON Schema its
//! value must satisfy. The compiler refuses a schema on a field that is not
//! `json`, a schema that does not compile, a default that does not fit its
//! field, and a required input with a default; the plan keeps what a host
//! needs to check a run.
//!
//! Swedish Embedded AB implements solutions for typed, validated contracts
//! between agent workflows and the systems that call them for its clients.
//! If your team needs expertise in reliable agent interfaces then you can
//! procure our services by sending an email to info@swedishembedded.com.

use serde_json::json;
use sven_harness_spec::compile_str;

fn doc(inputs: &str, outputs: &str) -> String {
    format!(
        r#"
api_version: "2"
name: contract
inputs: {inputs}
outputs: {outputs}
execution: {{ limits: {{ model_turns: 2 }} }}
workflow:
  - name: work
    task: Work.
"#
    )
}

const FIELDS: &str = r#"{ type: json, schema: { type: array, items: { type: string } } }"#;

#[test]
fn optional_inputs_defaults_and_schemas_reach_the_plan() {
    let plan = compile_str(&doc(
        &format!(
            "{{ document: file, pages: {{ type: number, default: 1 }}, notes: {{ type: string, required: false }}, fields: {FIELDS} }}"
        ),
        "{ extraction: { type: json, value: \"{{ tasks.work.output }}\", schema: { type: object } } }",
    ))
    .unwrap_or_else(|e| panic!("compiles: {e}"));
    let inputs = plan.inputs.as_ref().unwrap();
    assert!(inputs["document"].required);
    assert!(!inputs["pages"].required);
    assert_eq!(inputs["pages"].default, Some(json!(1)));
    assert!(!inputs["notes"].required && inputs["notes"].default.is_none());
    assert_eq!(inputs["fields"].schema.as_ref().unwrap()["type"], "array");
    let outputs = plan.outputs.as_ref().unwrap();
    assert_eq!(
        outputs["extraction"].schema,
        Some(json!({ "type": "object" }))
    );
}

#[test]
fn a_plan_without_the_new_fields_keeps_its_digest_form() {
    // A field declared the old way serializes as it always did.
    let plan = compile_str(&doc(
        "{ a: string, b: { type: number, description: B } }",
        "{}",
    ))
    .unwrap();
    assert_eq!(
        serde_json::to_value(plan.inputs.unwrap()).unwrap(),
        json!({ "a": "string", "b": { "type": "number", "description": "B" } })
    );
}

#[test]
fn ill_formed_contracts_are_refused() {
    for (inputs, outputs, says) in [
        (
            "{ a: { type: string, schema: { type: string } } }",
            "{}",
            "json",
        ),
        (
            "{ a: { type: json, schema: { type: 12 } } }",
            "{}",
            "does not compile",
        ),
        ("{ a: { type: number, default: many } }", "{}", "default"),
        (
            "{ a: { type: json, default: [1], schema: { type: array, items: { type: string } } } }",
            "{}",
            "default",
        ),
        (
            "{ a: { type: string, required: true, default: x } }",
            "{}",
            "required",
        ),
        (
            "{}",
            "{ o: { type: string, value: x, schema: { type: string } } }",
            "json",
        ),
    ] {
        let error = compile_str(&doc(inputs, outputs))
            .err()
            .unwrap_or_else(|| panic!("{inputs} {outputs} is refused"))
            .to_string();
        assert!(error.contains(says), "{inputs} {outputs}: {error}");
    }
}
