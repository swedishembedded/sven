// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 SCX-1, STP-5, FLD-1): `context: conversation | own` on
//! `agent` and on a task says where a message step's turns are taken. A
//! document that does not say compiles to the plan it always did.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in letting an agent follow a
//! plan inside the conversation a person works in, then you can procure our
//! services by sending an email to info@swedishembedded.com.

use sven_harness_spec::{compile_str, HarnessPlan, PlanPrimitive, StepContext};

const BASE: &str = r#"
api_version: "2"
name: refactor
execution: { limits: { steps: 200, model_turns: 100, tool_calls: 100 } }
inputs:
  test_command: { type: string, default: "true" }
variables:
  files: { type: json, description: "Paths to refactor, as a JSON array" }
workflow:
  - name: list
    description: List the files
    task: "List every file."
    vars: { files: required }
  - name: each
    for_each: { source: { variable: files } }
    do:
      - name: refactor
        task: "Refactor {{ item }}"
        done: "The file uses the new logger."
      - name: test
        command: "{{ inputs.test_command }}"
        repair: { attempts: 2 }
"#;

fn with_context(doc: &str, context: &str) -> String {
    doc.replace(
        "execution:",
        &format!("agent: {{ context: {context}, tools: [read_file] }}\nexecution:"),
    )
}

fn agents(plan: &HarnessPlan) -> Vec<(&str, Option<StepContext>)> {
    plan.steps
        .values()
        .filter_map(|s| match &s.primitive {
            PlanPrimitive::Agent { context, .. } => Some((s.id.as_str(), *context)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_document_without_context_compiles_to_the_plan_it_always_did() {
    let tools = BASE.replace("execution:", "agent: { tools: [read_file] }\nexecution:");
    let own = with_context(BASE, "own");
    let plain = compile_str(&tools).expect("compiles");
    let explicit = compile_str(&own).expect("compiles");
    assert_eq!(plain.digest, explicit.digest, "`own` is the default");
    let json = serde_json::to_string(&plain).unwrap();
    assert!(
        !json.contains("context"),
        "no new key in an old plan: {json}"
    );
    assert!(!json.contains("verdict"), "{json}");
    assert!(agents(&plain).iter().all(|(_, c)| c.is_none()));
}

#[test]
fn every_agent_step_of_a_conversation_plan_takes_its_turns_in_the_conversation() {
    let plan = compile_str(&with_context(BASE, "conversation")).expect("compiles");
    assert_eq!(plan.context, Some(StepContext::Conversation));
    let agents = agents(&plan);
    assert!(agents.len() >= 3, "work, fill and repair turns: {agents:?}");
    for (id, context) in agents {
        assert_eq!(context, Some(StepContext::Conversation), "{id}");
    }
}

#[test]
fn a_task_can_name_its_own_context_inside_a_conversation_plan() {
    let doc = with_context(BASE, "conversation").replace(
        "        task: \"Refactor {{ item }}\"",
        "        context: own\n        task: \"Refactor {{ item }}\"",
    );
    let plan = compile_str(&doc).expect("compiles");
    let Some(PlanPrimitive::Agent { context, .. }) =
        plan.step("refactor__work").map(|s| &s.primitive)
    else {
        panic!("an agent step")
    };
    assert_eq!(*context, None, "own is the default and is not written");
    assert!(matches!(
        plan.step("test__v0_command_a0_repair")
            .map(|s| &s.primitive),
        Some(PlanPrimitive::Agent {
            context: Some(StepContext::Conversation),
            ..
        })
    ));
}

#[test]
fn a_message_step_without_checks_is_decided_by_the_model_s_verdict_against_its_done_text() {
    let plan = compile_str(&with_context(BASE, "conversation")).expect("compiles");
    let verdict = |id: &str| match plan.step(id).map(|s| &s.primitive) {
        Some(PlanPrimitive::Agent { verdict, .. }) => verdict.as_ref().and_then(|t| t.literal()),
        other => panic!("{id}: {other:?}"),
    };
    assert_eq!(
        verdict("refactor__work").as_deref(),
        Some("The file uses the new logger.")
    );
    assert_eq!(
        verdict("list__work").as_deref(),
        Some("List every file."),
        "a step without a done text uses its prompt"
    );
}

#[test]
fn a_step_with_checks_has_no_verdict() {
    let doc = with_context(BASE, "conversation")
        .replace(
            "        done: \"The file uses the new logger.\"",
            "        verify: [tests]",
        )
        .replace(
            "workflow:\n",
            "gates:\n  tests: { command: [make, test] }\nworkflow:\n",
        );
    let plan = compile_str(&doc).expect("compiles");
    assert!(matches!(
        plan.step("refactor__work").map(|s| &s.primitive),
        Some(PlanPrimitive::Agent { verdict: None, .. })
    ));
}

#[test]
fn a_conversation_task_names_variables_without_a_tool_list_and_gets_one_fill_turn() {
    let doc = BASE.replace("execution:", "agent: { context: conversation }\nexecution:");
    let plan =
        compile_str(&doc).expect("a conversation fills fields by the loop call, not by tools");
    for step in plan.steps.values() {
        if let PlanPrimitive::Agent { tools, .. } = &step.primitive {
            let names = tools.clone().unwrap_or_default();
            assert!(
                !names.iter().any(|t| t.starts_with("harness_vars")),
                "{}: {names:?}",
                step.id
            );
        }
    }
    let fills: Vec<_> = plan
        .steps
        .values()
        .filter(
            |s| matches!(&s.primitive, PlanPrimitive::Agent { origin: Some(o), .. } if o == "fill"),
        )
        .collect();
    assert_eq!(
        fills.len(),
        1,
        "one fill turn, not two reminders: {fills:?}"
    );
}

#[test]
fn an_unknown_context_is_refused_with_the_two_that_exist() {
    let error = compile_str(&with_context(BASE, "elsewhere"))
        .expect_err("refused")
        .to_string();
    assert!(
        error.contains("conversation") && error.contains("own"),
        "{error}"
    );
}
