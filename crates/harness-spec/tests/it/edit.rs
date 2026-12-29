// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a harness document is changed by an ordered list of key-path
//! operations (set, remove, insert, move, rename) that is validated by the
//! compiler as a whole. One call carries many operations; it answers either
//! the new document with its digests and what changed, or every error with
//! its path, and a refused edit changes nothing. A stated base digest that is
//! not the document's is refused with the current one.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in letting agents and people
//! change running agent programs safely then you can procure our services by
//! sending an email to info@swedishembedded.com.

use sven_harness_spec::edit::{apply_edits, read_part, revision_digest, EditOp, EditRefusal};
use sven_harness_spec::HarnessBundle;

const DOC: &str = r#"# SPDX-License-Identifier: Apache-2.0
# A header comment that must survive an edit.
api_version: "2"
name: editable
execution:
  limits: { model_turns: 20 }
gates:
  test: { command: [sh, test.sh], timeout: 30 }
  lint: { command: [sh, lint.sh], timeout: 30 }
workflow:
  - name: plan
    task: Plan the change.
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test, lint]
outputs:
  plan: { type: string, value: "{{ tasks.plan.output }}" }
"#;

fn bundle(document: &str) -> HarnessBundle {
    HarnessBundle {
        document: document.to_string(),
        ..HarnessBundle::default()
    }
}

fn ops(json: &str) -> Vec<EditOp> {
    serde_json::from_str(json).expect("operations are JSON")
}

#[test]
fn one_call_applies_many_operations_and_says_what_changed() {
    let edit = ops(r#"[
        {"op": "set", "path": "tasks.implement.task", "value": "Implement {{ tasks.plan.output }} with tests."},
        {"op": "set", "path": "tasks.implement.repair.attempts", "value": 2},
        {"op": "remove", "path": "gates.lint"},
        {"op": "set", "path": "tasks.implement.verify", "value": ["test"]},
        {"op": "insert", "task": {"name": "review", "task": "Review {{ tasks.implement.output }}."}, "after": "implement"},
        {"op": "insert", "task": {"name": "setup", "task": "Prepare."}, "before": "plan"},
        {"op": "move", "task": "setup", "after": "plan"},
        {"op": "rename", "task": "plan", "to": "design"}
    ]"#);
    let base = bundle(DOC);
    let done = apply_edits(&base, &edit, Some(&revision_digest(&base))).expect("applies");

    let document = &done.document;
    assert!(document.starts_with("# SPDX-License-Identifier: Apache-2.0\n# A header comment"));
    let at = |text: &str| {
        document
            .find(text)
            .unwrap_or_else(|| panic!("no {text} in\n{document}"))
    };
    assert!(at("api_version") < at("workflow:"), "key order is kept");
    assert!(at("name: design") < at("name: setup"));
    assert!(at("name: setup") < at("name: implement"));
    assert!(at("name: implement") < at("name: review"));
    assert!(
        !document.contains("tasks.plan"),
        "references follow the rename"
    );
    assert!(!document.contains("lint"));

    let plan = sven_harness_spec::compile_str(document).expect("the result compiles");
    assert_eq!(done.plan_digest, plan.digest);
    assert_eq!(done.revision_digest, revision_digest(&bundle(document)));
    let summary = &done.summary;
    assert_eq!(summary.added, ["review", "setup"]);
    assert!(summary.removed.is_empty());
    assert_eq!(
        summary.renamed,
        [("plan".to_string(), "design".to_string())]
    );
    assert!(summary.changed.contains(&"implement".to_string()));
    assert!(summary.keys_changed.contains(&"gates".to_string()));
    assert!(done.text.contains("added review, setup"), "{}", done.text);
}

#[test]
fn a_refused_edit_reports_every_error_with_its_path() {
    let edit = ops(r#"[
        {"op": "set", "path": "tasks.nosuch.task", "value": "x"},
        {"op": "set", "path": "tasks.plan.task", "value": "Plan it."},
        {"op": "insert", "task": {"name": "plan", "task": "again"}},
        {"op": "set", "path": "tasks.implement.name", "value": "build"},
        {"op": "move", "task": "plan", "before": "ghost"}
    ]"#);
    let Err(EditRefusal::Invalid { errors }) = apply_edits(&bundle(DOC), &edit, None) else {
        panic!("refused");
    };
    let places: Vec<(Option<usize>, &str)> =
        errors.iter().map(|e| (e.op, e.path.as_str())).collect();
    assert_eq!(
        places,
        [
            (Some(0), "tasks.nosuch.task"),
            (Some(2), "tasks.plan"),
            (Some(3), "tasks.implement.name"),
            (Some(4), "tasks.ghost"),
        ]
    );
    assert!(
        errors[0].message.contains("implement"),
        "names the known tasks"
    );

    // What the compiler refuses comes back with the place it names.
    let edit = ops(r#"[{"op": "set", "path": "tasks.implement.verify", "value": ["nosuch"]}]"#);
    let Err(EditRefusal::Invalid { errors }) = apply_edits(&bundle(DOC), &edit, None) else {
        panic!("refused");
    };
    assert_eq!(errors.len(), 1);
    assert_eq!(
        (errors[0].op, errors[0].path.as_str()),
        (None, "tasks.implement")
    );
    assert!(errors[0].message.contains("nosuch"));
}

#[test]
fn every_compile_error_of_the_result_comes_back_with_its_path() {
    // Mistakes in several tasks are each reported, not only the first the
    // compiler meets: malformed tasks, references to undeclared gates, and
    // templates over tasks that have not run. (A document that does not
    // parse is not validated, so each kind is its own edit.)
    let refused = |json: &str| {
        let Err(EditRefusal::Invalid { errors }) = apply_edits(&bundle(DOC), &ops(json), None)
        else {
            panic!("refused: {json}");
        };
        assert!(errors.iter().all(|e| e.op.is_none()), "{errors:#?}");
        let mut paths: Vec<String> = errors.iter().map(|e| e.path.clone()).collect();
        paths.sort_unstable();
        paths
    };
    assert_eq!(
        refused(
            r#"[
            {"op": "set", "path": "tasks.plan.verifies", "value": []},
            {"op": "set", "path": "tasks.implement.repairs", "value": 1}
        ]"#
        ),
        ["tasks.implement", "tasks.plan"]
    );
    assert_eq!(
        refused(
            r#"[
            {"op": "set", "path": "tasks.plan.verify", "value": ["nosuch"]},
            {"op": "set", "path": "tasks.implement.verify", "value": ["ghost", "test", "lint"]}
        ]"#
        ),
        ["tasks.implement", "tasks.plan"]
    );
    assert_eq!(
        refused(
            r#"[
            {"op": "set", "path": "tasks.plan.task", "value": "Use {{ tasks.implement.output }}."},
            {"op": "set", "path": "tasks.implement.task", "value": "Use {{ tasks.later.output }}."}
        ]"#
        ),
        ["tasks.implement", "tasks.plan"]
    );
}

#[test]
fn a_base_that_is_not_the_current_revision_is_refused_as_stale() {
    let edit = ops(r#"[{"op": "set", "path": "tasks.plan.task", "value": "Plan it."}]"#);
    let base = bundle(DOC);
    match apply_edits(&base, &edit, Some("0000")) {
        Err(EditRefusal::Stale { current }) => assert_eq!(current, revision_digest(&base)),
        other => panic!("not refused as stale: {other:?}"),
    }
}

#[test]
fn two_edits_from_one_revision_one_applies_and_the_other_is_refused_then_applies_again() {
    let first = ops(r#"[{"op": "set", "path": "tasks.plan.task", "value": "Plan it well."}]"#);
    let second = ops(r#"[{"op": "set", "path": "tasks.implement.repair.attempts", "value": 3}]"#);
    let revision = bundle(DOC);
    let base = revision_digest(&revision);

    let accepted = apply_edits(&revision, &first, Some(&base)).expect("the first edit applies");
    let current = bundle(&accepted.document);

    // The second editor sends its edit, made on the older revision, to the
    // store, which now holds the first editor's revision.
    let Err(EditRefusal::Stale { current: named }) = apply_edits(&current, &second, Some(&base))
    else {
        panic!("the second edit, made on the older revision, must be refused as stale");
    };
    assert_eq!(
        named, accepted.revision_digest,
        "the refusal names the revision to apply again on"
    );

    let again = apply_edits(&current, &second, Some(&named))
        .expect("applied again on the current revision");
    assert!(
        again.document.contains("Plan it well."),
        "the first edit is kept"
    );
    assert!(
        again.document.contains("attempts: 3"),
        "the second edit is made"
    );
}

#[test]
fn a_part_is_read_by_the_path_an_edit_names() {
    let verify = read_part(DOC, Some("tasks.implement.verify")).expect("reads");
    assert_eq!(verify, serde_json::json!(["test", "lint"]));
    let whole = read_part(DOC, None).expect("reads");
    assert_eq!(whole["name"], "editable");
    let error = read_part(DOC, Some("gates.nosuch")).expect_err("no such gate");
    assert_eq!(error.path, "gates.nosuch");
    assert!(error.message.contains("lint") && error.message.contains("test"));
}

const LOOPED: &str = r#"api_version: "2"
name: looped
execution:
  limits: { model_turns: 20 }
workflow:
  - name: plan
    task: Plan the change.
  - name: sweep
    for_each: { source: { json: { file: files.json, pointer: /items } }, id: path }
    do:
      - name: tidy
        task: "Tidy {{ item.path }}."
      - name: lint
        task: "Lint {{ item.path }}."
"#;

fn names(document: &str) -> Vec<String> {
    document
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("- name: "))
        .map(str::to_string)
        .collect()
}

/// Spec (SL-SPEC-014 PAN-13, PAN-14): the paths a surface sends. A step is
/// removed by `tasks.<name>` and moved by its plain name, wherever it is
/// written, and a step is added to a for-each's body with `into` (or `after` a
/// step of the body), so a pane that is not running can edit every step.
#[test]
fn a_surface_removes_moves_and_inserts_steps_of_a_for_each_body_by_name() {
    let base = bundle(LOOPED);
    let done = |json: &str| {
        apply_edits(&base, &ops(json), None)
            .unwrap_or_else(|e| panic!("refused: {e:?}"))
            .document
    };
    assert_eq!(
        names(&done(r#"[{"op": "remove", "path": "tasks.tidy"}]"#)),
        ["plan", "sweep", "lint"]
    );
    assert_eq!(
        names(&done(
            r#"[{"op": "move", "task": "lint", "before": "tidy"}]"#
        )),
        ["plan", "sweep", "lint", "tidy"]
    );
    // Into the body.
    assert_eq!(
        names(&done(
            r#"[{"op": "move", "task": "plan", "into": "sweep"}]"#
        )),
        ["sweep", "tidy", "lint", "plan"]
    );
    // A new step at the end of the body, and one beside a step of it.
    let added = done(
        r#"[{"op": "insert", "task": {"name": "commit", "task": "Commit {{ item.path }}."}, "into": "sweep"},
            {"op": "insert", "task": {"name": "test", "task": "Test {{ item.path }}."}, "after": "tidy"}]"#,
    );
    assert_eq!(
        names(&added),
        ["plan", "sweep", "tidy", "test", "lint", "commit"]
    );
}
