// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a person gate is checked like any gate and lowers to a `person`
//! step whose three ways out are the verdicts. It runs nothing on the
//! machine, so it needs no capability, and it is always required: a
//! person's verdict is never only recorded.
//!
//! Swedish Embedded AB implements solutions for putting a person's judgement
//! inside an automated agent workflow for its clients. If your team needs
//! expertise in supervised agent work then you can procure our services by
//! sending an email to info@swedishembedded.com.

use sven_harness_spec::{compile_str, PlanPrimitive};

const DOC: &str = r#"
api_version: "2"
name: approved
execution: { limits: { model_turns: 4 } }
gates:
  approval:
    person: { instructions: "Ship {{ tasks.draft.output }}?" }
workflow:
  - name: draft
    task: Draft the release notes.
    verify: [approval]
"#;

#[test]
fn a_person_gate_lowers_to_a_person_step_that_needs_no_capability() {
    let plan = compile_str(DOC).expect("compiles");
    let (_, person) = plan
        .steps
        .iter()
        .find(|(_, s)| matches!(s.primitive, PlanPrimitive::Person { .. }))
        .expect("a person step");
    let labels: Vec<&str> = person.primitive.edges().iter().map(|e| e.label).collect();
    assert_eq!(labels, ["passes", "fails", "blocked"]);
    assert!(
        plan.capabilities.is_empty(),
        "nothing runs: {:?}",
        plan.capabilities
    );
}

#[test]
fn a_person_gate_is_never_soft_and_has_no_metrics() {
    let soft = DOC.replace(
        "verify: [approval]",
        "verify: [{gate: approval, required: false}]",
    );
    assert!(compile_str(&soft).is_err());
    let metric = DOC.replace(
        "verify: [approval]",
        "verify: [{metric: approval.score, gte: 1}]",
    );
    let error = compile_str(&metric).expect_err("refused").to_string();
    assert!(error.contains("person"), "{error}");
}
