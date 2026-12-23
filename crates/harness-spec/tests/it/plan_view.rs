// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: the plan view folds a compiled revision into the author's units
//! (tasks, checks, repairs, loops, imports, publications) with stable ids,
//! their hierarchy, execution edges, data bindings and per-task digests, and
//! every sample's view fits its committed JSON Schema.
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in presenting what a
//! long-running agent job does before and while it runs then you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use sven_harness_spec::package::load_package_file;
use sven_harness_spec::plan_view::{plan_view, NodeKind, PlanView, PLAN_VIEW_SCHEMA};
use sven_harness_spec::HarnessBundle;

const DOC: &str = r#"
api_version: "2"
name: view
inputs:
  topic: string
  items: json
execution:
  limits: { model_turns: 30 }
imports:
  review: ./review.yaml
gates:
  test: { command: [sh, test.sh], timeout: 30 }
  lint: { command: [sh, lint.sh], timeout: 30 }
workflow:
  - name: plan
    model_only: true
    task: "Plan {{ inputs.topic }}."
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test, { gate: lint, required: false }]
    repair: { attempts: 1 }
    publish: [report.md]
  - name: sweep
    for_each: { source: { input: items }, max_items: 4 }
    do:
      - name: fix
        task: "Fix {{ item }}."
  - name: reviewed
    use: review
    with: { subject: "{{ tasks.implement.output }}" }
outputs:
  verdict: { type: string, value: "{{ tasks.reviewed.output.verdict }}" }
"#;

const REVIEW: &str = r#"
api_version: "2"
name: reviewer
inputs:
  subject: string
execution:
  limits: { model_turns: 4 }
workflow:
  - name: judge
    task: "Judge {{ inputs.subject }}"
outputs:
  verdict: { type: string, value: "{{ tasks.judge.output }}" }
"#;

fn bundle() -> HarnessBundle {
    HarnessBundle {
        document: DOC.to_string(),
        imports: BTreeMap::from([("review.yaml".to_string(), REVIEW.to_string())]),
        ..HarnessBundle::default()
    }
}

/// The view's invariants, whatever the document: ids are unique, parents and
/// edge ends exist, every compiled step belongs to exactly one node, and each
/// task carries the digest the plan computed for it.
fn assert_consistent(view: &PlanView, bundle: &HarnessBundle) {
    let plan = bundle.compile().expect("compiles").plan;
    let ids: BTreeSet<&str> = view.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids.len(), view.nodes.len(), "node ids are unique");
    assert!(ids.contains(view.entry.as_str()));
    for node in &view.nodes {
        if let Some(parent) = &node.parent {
            let parent = view.nodes.iter().find(|n| &n.id == parent).expect("parent");
            assert!(parent.children.contains(&node.id));
        }
    }
    for edge in &view.edges {
        assert!(ids.contains(edge.from.as_str()) && ids.contains(edge.to.as_str()));
    }
    let mut steps: Vec<&str> = view
        .nodes
        .iter()
        .flat_map(|n| n.steps.iter().map(String::as_str))
        .collect();
    steps.sort_unstable();
    let compiled: Vec<&str> = plan.steps.keys().map(String::as_str).collect();
    assert_eq!(steps, compiled, "every step belongs to exactly one node");
    for (task, digest) in &plan.task_digests {
        let node = view
            .nodes
            .iter()
            .find(|n| &n.id == task)
            .expect("task node");
        assert_eq!(node.digest.as_ref(), Some(digest));
    }
    assert_eq!(view.plan_digest, plan.digest);
    assert_eq!(view.bundle_digest, bundle.digest());
}

#[test]
fn the_view_names_tasks_checks_repairs_loops_imports_and_publications() {
    let bundle = bundle();
    let view = plan_view(&bundle).expect("view");
    assert_consistent(&view, &bundle);
    let kind = |id: &str| {
        view.nodes
            .iter()
            .find(|n| n.id == id)
            .unwrap_or_else(|| panic!("no node {id}"))
    };
    assert_eq!(kind("plan").kind, NodeKind::Model);
    assert_eq!(kind("implement").kind, NodeKind::Agent);
    assert_eq!(kind("implement/check/test").kind, NodeKind::Check);
    assert_eq!(kind("implement/check/test").required, Some(true));
    assert_eq!(kind("implement/check/lint").required, Some(false));
    assert_eq!(kind("implement/repair").kind, NodeKind::Repair);
    assert_eq!(kind("implement/publish").kind, NodeKind::Publish);
    assert_eq!(kind("sweep").kind, NodeKind::ForEach);
    assert_eq!(kind("fix").parent.as_deref(), Some("sweep"));
    let reviewed = kind("reviewed");
    assert_eq!(reviewed.kind, NodeKind::Use);
    assert_eq!(
        reviewed.import.as_ref().map(|i| i.harness.as_str()),
        Some("reviewer")
    );
    let source = kind("implement").source.clone().expect("source");
    assert_eq!(source.path, "tasks.implement");
    assert_eq!(source.pointer, "/workflow/1");
    assert_eq!(
        source.line,
        Some(
            1 + DOC
                .lines()
                .position(|l| l.contains("name: implement"))
                .unwrap() as u64
        )
    );

    // Execution order between tasks, and data bindings apart from it.
    let flows = |from: &str, to: &str| view.edges.iter().any(|e| e.from == from && e.to == to);
    assert!(flows("plan", "implement"));
    let reads = |from: &str, to: &str| view.bindings.iter().any(|b| b.from == from && b.to == to);
    assert!(reads("$input/topic", "plan"));
    assert!(reads("plan", "implement"));
    assert!(reads("reviewed", "$output/verdict"));
    assert!(!reads("plan", "reviewed"));
}

#[test]
fn every_sample_has_a_consistent_view_that_fits_the_committed_schema() {
    let schema: serde_json::Value = serde_json::from_str(PLAN_VIEW_SCHEMA).expect("JSON");
    let validator = jsonschema::validator_for(&schema).expect("a valid JSON Schema");
    let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples/harnesses");
    let mut seen = 0;
    for entry in std::fs::read_dir(&samples).expect("samples") {
        let main = entry.expect("entry").path().join("harness.yaml");
        if !main.is_file() {
            continue;
        }
        let bundle = load_package_file(&main).expect("sample loads");
        let view = plan_view(&bundle).unwrap_or_else(|e| panic!("{}: {e}", main.display()));
        assert_consistent(&view, &bundle);
        let json = serde_json::to_value(&view).unwrap();
        assert!(
            validator.is_valid(&json),
            "{} fits the schema",
            main.display()
        );
        let back: PlanView = serde_json::from_value(json).unwrap();
        assert_eq!(back, view);
        seen += 1;
    }
    assert!(seen > 5, "the samples were found");
}
