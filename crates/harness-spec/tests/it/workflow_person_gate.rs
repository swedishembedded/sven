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

fn with_role(role: &str) -> String {
    DOC.replace(
        "person: { instructions: \"Ship {{ tasks.draft.output }}?\" }",
        &format!("person: {{ instructions: \"Ship it?\", role: {role} }}"),
    )
}

#[test]
fn a_person_gate_may_name_the_role_that_decides_and_the_plan_carries_it() {
    let plan = compile_str(&with_role("release-manager")).expect("compiles");
    let role = plan
        .steps
        .iter()
        .find_map(|(_, s)| match &s.primitive {
            PlanPrimitive::Person { role, .. } => Some(role.clone()),
            _ => None,
        })
        .expect("a person step");
    assert_eq!(role.as_deref(), Some("release-manager"));
}

#[test]
fn a_person_gate_without_a_role_names_nobody() {
    let plan = compile_str(DOC).expect("compiles");
    assert!(plan
        .steps
        .iter()
        .all(|(_, s)| !matches!(&s.primitive, PlanPrimitive::Person { role: Some(_), .. })));
}

#[test]
fn a_role_is_a_simple_identifier() {
    for bad in [
        "\"\"",
        "Release",
        "\"a b\"",
        "\"-x\"",
        "\"x/y\"",
        &format!("\"a{}\"", "b".repeat(64)),
    ] {
        assert!(compile_str(&with_role(bad)).is_err(), "{bad} is refused");
    }
    for good in ["a", "legal.counsel", "qa_lead-2"] {
        assert!(compile_str(&with_role(good)).is_ok(), "{good} is accepted");
    }
}

fn with_subject(subject: &str) -> String {
    DOC.replace(
        "person: { instructions: \"Ship {{ tasks.draft.output }}?\" }",
        &format!("person: {{ instructions: \"Ship it?\", subject: {subject} }}"),
    )
}

#[test]
fn a_person_gate_may_name_what_is_reviewed_and_the_plan_carries_it() {
    for (written, kind) in [
        ("{ changes: \"{{ tasks.draft.output }}\" }", "changes"),
        ("{ artifact: \"notes-v1\" }", "artifact"),
        ("{ item: \"the enclosure prototype\" }", "item"),
    ] {
        let plan = compile_str(&with_subject(written)).expect("compiles");
        let subject = plan
            .steps
            .iter()
            .find_map(|(_, s)| match &s.primitive {
                PlanPrimitive::Person { subject, .. } => subject.clone(),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{written}: the person step carries the subject"));
        assert_eq!(
            serde_json::to_value(subject.kind).unwrap(),
            kind,
            "{written}"
        );
    }
}

#[test]
fn a_subject_names_one_kind_and_something_to_review() {
    for bad in [
        "{ changes: \"\" }",
        "{ changes: a, item: b }",
        "{ diff: a }",
        "\"a\"",
    ] {
        assert!(compile_str(&with_subject(bad)).is_err(), "{bad} is refused");
    }
}
