// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-002 RUN-6, ADR 0009 amendment): a task declares that its
//! work has an effect outside the machine with `effect: external`. The plan
//! lists it with the tasks that must not repeat on their own (`no_retry`),
//! exactly as the earlier spelling `retry: never` does, so both mean the same
//! program; the document schema and the parser agree on the key, and a value
//! the language does not define is refused.
//!
//! Swedish Embedded AB implements solutions for agent workflows that never
//! repeat a deployment or a message by accident, for its clients. If your
//! team needs expertise in declarative agent workflows with outside effects
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use sven_harness_spec::{compile_str, DOCUMENT_SCHEMA};

const RELEASE: &str = r#"
api_version: "2"
name: release
execution: { limits: { model_turns: 10 } }
capabilities: [ExecuteShell]
workflow:
  - name: build
    task: Build the firmware.
  - name: push
    effect: external
    command: [git, push]
"#;

#[test]
fn an_external_effect_reaches_the_plan_as_a_task_that_must_not_repeat() {
    let plan = compile_str(RELEASE).expect("compiles");
    assert!(plan.no_retry.contains("push"), "{:?}", plan.no_retry);
    assert!(!plan.no_retry.contains("build"));

    // The earlier spelling is the same program.
    let earlier = compile_str(&RELEASE.replace("effect: external", "retry: never")).unwrap();
    assert_eq!(earlier.digest, plan.digest);
}

#[test]
fn an_effect_the_language_does_not_define_is_refused() {
    let refused = compile_str(&RELEASE.replace("effect: external", "effect: somewhere"));
    assert!(refused.is_err(), "{refused:?}");
}

#[test]
fn the_document_schema_knows_the_key() {
    let schema: serde_json::Value = serde_json::from_str(DOCUMENT_SCHEMA).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let as_json = |yaml: &str| serde_yaml::from_str::<serde_json::Value>(yaml).unwrap();
    assert!(validator.is_valid(&as_json(RELEASE)));
    assert!(!validator.is_valid(&as_json(
        &RELEASE.replace("effect: external", "effect: somewhere")
    )));
}
