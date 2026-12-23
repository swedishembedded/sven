// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a task's `command` is its work, written as an argv, a script or a
//! command gate's object. It is lowered onto the gate step (one way a
//! command runs), exercises the shell capability, and is exclusive with the
//! keys of a model turn.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in mixing scripted build steps
//! and agent work in one reviewable program then you can procure our services
//! by sending an email to info@swedishembedded.com.

use sven_harness_spec::{compile_str, PlanPrimitive};

fn doc(task: &str) -> String {
    format!(
        "api_version: \"2\"\nname: cmd\nexecution: {{ limits: {{ model_turns: 4 }} }}\nworkflow:\n  - name: build\n{task}\n  - name: use\n    task: \"Saw {{{{ tasks.build.output.exit_code }}}}\"\n"
    )
}

#[test]
fn every_form_of_a_command_task_lowers_onto_a_gate_step() {
    for form in [
        "    command: [make, all]",
        "    command: make all",
        "    command: { run: make all, timeout: 30, env: { MODE: fast } }",
    ] {
        let plan = compile_str(&doc(form)).unwrap_or_else(|e| panic!("{form}: {e}"));
        let gates = plan
            .steps
            .values()
            .filter(|s| matches!(s.primitive, PlanPrimitive::Gate { .. }))
            .count();
        assert_eq!(gates, 1, "{form}");
        assert!(
            plan.capabilities.iter().any(|c| c == "ExecuteShell"),
            "{form}: {:?}",
            plan.capabilities
        );
    }
}

#[test]
fn a_command_task_takes_no_prompt_and_no_model_settings() {
    for (form, word) in [
        ("    command: [make]\n    task: Also think.", "task"),
        ("    command: [make]\n    model_only: true", "model_only"),
        ("    command: [make]\n    tools: [shell]", "tools"),
        ("    command: { command: [make], metrics: { cov: { file: c.json, pointer: /p, type: number } } }", "metrics"),
        ("    command: []", "command"),
    ] {
        let error = compile_str(&doc(form)).expect_err(form).to_string();
        assert!(error.contains("build") && error.contains(word), "{form}: {error}");
    }
}
