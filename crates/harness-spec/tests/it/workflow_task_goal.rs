// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a task's agent can have a goal, decided by a named command gate or
//! by the agent's report; the workflow itself has none. The goal travels in
//! the task's agent step, with the gate step its check runs and the step a
//! goal given up on continues at.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use sven_harness_spec::{compile_str, PlanPrimitive};

const DOC: &str = r#"
api_version: "2"
name: goal_spec
execution: { limits: { model_turns: 9 } }
gates:
  tests: { command: [make, test] }
workflow:
  - name: fix
    task: Fix the parser.
    goal: { objective: "make test passes", check: tests, max_turns: 6 }
"#;

#[test]
fn the_goal_travels_in_the_agent_step_with_its_check_and_its_failure() {
    let plan = compile_str(DOC).expect("compiles");
    let Some(PlanPrimitive::Agent {
        goal: Some(goal), ..
    }) = plan.step("fix__work").map(|s| &s.primitive)
    else {
        panic!("the work step carries the goal")
    };
    assert_eq!(goal.objective, "make test passes");
    assert_eq!(goal.max_turns, Some(6));
    let check = goal.check.as_deref().expect("a check");
    assert!(matches!(
        plan.step(check).map(|s| &s.primitive),
        Some(PlanPrimitive::Gate { .. })
    ));
    assert!(matches!(
        plan.step(&goal.on_given_up).map(|s| &s.primitive),
        Some(PlanPrimitive::Fail { code: Some(code), .. }) if code == "goal_given_up"
    ));
    assert!(plan.capabilities.iter().any(|c| c == "ExecuteShell"));
}

#[test]
fn a_loop_has_no_goal_and_only_an_agent_task_does() {
    let top = DOC.replace("name: goal_spec", "name: goal_spec\ngoal: ship it");
    let error = compile_str(&top).expect_err("refused").to_string();
    assert!(error.contains("a loop has no goal"), "{error}");
    for (task, why) in [
        ("    goal: x\n    model_only: true", "model-only"),
        ("    goal: { objective: x, check: nosuch }", "nosuch"),
        ("    goal: { objective: x, max_turns: 0 }", "max_turns"),
    ] {
        let doc = DOC.replace(
            "    goal: { objective: \"make test passes\", check: tests, max_turns: 6 }",
            &format!("{task}\n    verify: [tests]"),
        );
        let error = compile_str(&doc).expect_err(task).to_string();
        assert!(error.contains(why), "{task}: {error}");
    }
}
