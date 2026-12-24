// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (UI-3): the pure model every client draws a loop with. A run's
//! journal entries project onto the nodes of its revision's plan view (step
//! started, attempt ended, gate verdict, run ended become node states), and
//! two revisions compare task by task through their definition digests.
//!
//! Swedish Embedded AB implements live views of long-running agent work for
//! its clients. If your team needs expertise in presenting what an agent
//! program is doing while it runs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use sven_harness_spec::plan_view::{plan_view, PlanView};
use sven_harness_spec::HarnessBundle;
use sven_journal::Entry;
use sven_plan_model::{diff_revisions, project_run, NodeStatus, RunStatus};

const DOC: &str = r#"
api_version: "2"
name: model
execution:
  limits: { model_turns: 30 }
gates:
  test: { command: [sh, test.sh], timeout: 30 }
workflow:
  - name: plan
    task: "Plan it."
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test]
  - name: sweep
    for_each: { source: { json: { file: items.json, pointer: /items } }, max_items: 4 }
    do:
      - name: fix
        task: "Fix {{ item }}."
"#;

fn view(document: &str) -> PlanView {
    plan_view(&HarnessBundle {
        document: document.to_string(),
        ..HarnessBundle::default()
    })
    .expect("the document compiles")
}

/// The first compiled step of node `id`.
fn step<'v>(view: &'v PlanView, id: &str) -> &'v str {
    &view.nodes.iter().find(|n| n.id == id).unwrap().steps[0]
}

/// Journal lines as a host writes them, numbered in order.
fn entries(bodies: &[String]) -> Vec<Entry> {
    bodies
        .iter()
        .enumerate()
        .map(|(i, body)| {
            serde_json::from_str(&format!(
                r#"{{"conversation":"c1","thread":"main","seq":{},"writer":{{"kind":"host","id":"h1"}},"at_ms":1766000000000,"body":{body}}}"#,
                i + 1
            ))
            .expect("a journal line")
        })
        .collect()
}

#[test]
fn a_runs_entries_become_the_states_of_its_plan_view_nodes() {
    let view = view(DOC);
    let check = view
        .nodes
        .iter()
        .find(|n| n.id == "implement/check/test")
        .unwrap();
    let (plan, implement, gate, fix) = (
        step(&view, "plan"),
        step(&view, "implement"),
        &check.steps[0],
        step(&view, "fix"),
    );
    let journal = entries(&[
        r#"{"kind":"run_started","run":"r0","plan_digest":"x","input_digest":"i"}"#.to_string(),
        format!(r#"{{"kind":"step_started","run":"r0","step":"{plan}","primitive":"agent"}}"#),
        r#"{"kind":"run_ended","run":"r0","conclusion":"cancelled"}"#.to_string(),
        format!(
            r#"{{"kind":"run_started","run":"r1","plan_digest":"{}","input_digest":"i"}}"#,
            view.plan_digest
        ),
        format!(r#"{{"kind":"step_started","run":"r1","step":"{plan}","primitive":"agent"}}"#),
        format!(r#"{{"kind":"attempt_ended","run":"r1","step":"{plan}","outcome":"completed"}}"#),
        format!(r#"{{"kind":"step_started","run":"r1","step":"{implement}","primitive":"agent"}}"#),
        format!(
            r#"{{"kind":"attempt_ended","run":"r1","step":"{implement}","outcome":"retried","reason":"timeout"}}"#
        ),
        format!(
            r#"{{"kind":"step_started","run":"r1","step":"{implement}","primitive":"agent","attempt":2}}"#
        ),
        format!(
            r#"{{"kind":"attempt_ended","run":"r1","step":"{implement}","outcome":"completed"}}"#
        ),
        format!(
            r#"{{"kind":"gate_verdict","run":"r1","step":"{gate}","passed":false,"gate":"test","exit_code":1}}"#
        ),
        format!(
            r#"{{"kind":"step_started","run":"r1","step":"{fix}","primitive":"agent","item":"a"}}"#
        ),
        format!(
            r#"{{"kind":"attempt_ended","run":"r1","step":"{fix}","outcome":"completed","item":"a"}}"#
        ),
        format!(
            r#"{{"kind":"step_started","run":"r1","step":"{fix}","primitive":"agent","item":"b"}}"#
        ),
        r#"{"kind":"some_later_kind","run":"r1"}"#.to_string(),
    ]);

    // Without a run named, the latest one is shown; an earlier run's
    // entries do not leak into it.
    let state = project_run(&view, &journal, None);
    assert_eq!(state.run.as_deref(), Some("r1"));
    assert_eq!(state.status, RunStatus::Running);
    let node = |id: &str| state.nodes.get(id).cloned().unwrap_or_default();
    assert_eq!(node("plan").status, NodeStatus::Passed);
    assert_eq!(node("implement").status, NodeStatus::Passed);
    assert_eq!(node("implement").attempts, 2);
    assert_eq!(node("implement/check/test").status, NodeStatus::Failed);
    assert_eq!(node("implement/check/test").passed, Some(false));
    assert_eq!(node("fix").status, NodeStatus::Running);
    assert_eq!(node("fix").items_completed, 1);
    assert_eq!(
        node("sweep").status,
        NodeStatus::Running,
        "a loop runs while its body does"
    );
    assert_eq!(node("$success").status, NodeStatus::Pending);

    // The run ends: what was still running is stopped, not left running.
    let mut ended = journal.clone();
    ended.extend(entries(&[
        r#"{"kind":"run_ended","run":"r1","conclusion":"stopped","reason":"model turns"}"#
            .to_string(),
    ]));
    let state = project_run(&view, &ended, Some("r1"));
    assert_eq!(state.status, RunStatus::Stopped);
    assert_eq!(state.reason.as_deref(), Some("model turns"));
    assert_eq!(state.nodes["fix"].status, NodeStatus::Stopped);
    assert_eq!(
        project_run(&view, &ended, Some("r0")).status,
        RunStatus::Cancelled
    );
}

#[test]
fn two_revisions_compare_task_by_task() {
    let before = view(DOC);
    let after = view(
        &DOC.replace("Plan it.", "Plan it well.")
            .replace(
                "  - name: implement",
                "  - name: setup\n    task: \"Set up.\"\n  - name: implement",
            )
            .replace(
                "      - name: fix\n        task: \"Fix {{ item }}.\"",
                "      - name: mend\n        task: \"Fix {{ item }}.\"",
            ),
    );
    let diff = diff_revisions(&before, &after);
    assert_eq!(diff.added, ["mend", "setup"]);
    assert_eq!(diff.removed, ["fix"]);
    assert_eq!(diff.changed, ["plan", "sweep"]);
    assert_eq!(diff.unchanged, ["implement"]);
}
