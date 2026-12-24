// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (LOOP-2, LOOP-3, EDIT-2): a harness v2 bundle is a shared document
//! that every editor holds a replica of. Edit operations become document
//! updates; replicas that exchange updates in any order reach the same
//! document; the document converts back to a harness bundle with the same
//! meaning; a merge that leaves the document invalid is kept and reported
//! with the path of every error, and only a valid document becomes a
//! revision.
//!
//! Swedish Embedded AB implements collaborative editing of agent programs for
//! its clients. If your team needs expertise in CRDTs for structured
//! documents then you can procure our services by sending an email to
//! info@swedishembedded.com.

use sven_harness_spec::edit::EditOp;
use sven_harness_spec::HarnessBundle;
use sven_loop_doc::LoopDoc;

const REFACTOR: &str = include_str!("../../../samples/harnesses/rust-refactor/harness.yaml");
const REVIEWED: &str = include_str!("../../../samples/harnesses/reviewed-change/harness.yaml");
const REVIEW: &str = include_str!("../../../samples/harnesses/reviewed-change/lib/review.yaml");

const SMALL: &str = r#"# A header comment that is kept.
api_version: "2"
name: shared
execution:
  limits: { model_turns: 20 }
gates:
  test: { command: [sh, test.sh], timeout: 30 }
workflow:
  - name: plan
    task: "Plan the change carefully, then list the files."
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test]
  - name: sweep
    for_each: { source: { json: { file: files.json, pointer: /items } }, id: path }
    do:
      - name: tidy
        task: "Tidy {{ item.path }}."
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

/// A replica that starts from everything `seed` has.
fn replica(seed: &LoopDoc, client_id: u64) -> LoopDoc {
    let doc = LoopDoc::with_client_id(client_id);
    doc.apply_update(&seed.diff(&[]).unwrap()).unwrap();
    doc
}

fn text(doc: &LoopDoc) -> String {
    doc.to_bundle().bundle.document
}

#[test]
fn a_bundle_converts_to_a_document_and_back_with_the_same_meaning() {
    let mut imports = std::collections::BTreeMap::new();
    imports.insert("lib/review.yaml".to_string(), REVIEW.to_string());
    for original in [
        bundle(REFACTOR),
        bundle(SMALL),
        HarnessBundle {
            document: REVIEWED.to_string(),
            imports,
            ..HarnessBundle::default()
        },
    ] {
        let doc = LoopDoc::from_bundle(&original, 1).expect("a harness document loads");
        let back = doc.to_bundle();
        assert!(back.errors.is_empty(), "{:?}", back.errors);
        assert_eq!(back.bundle.imports, original.imports);
        assert_eq!(
            back.bundle.compile().unwrap().digest,
            original.compile().unwrap().digest,
            "the same program"
        );
        // Another replica that loads the first one's state writes the very
        // same text: the text is a function of the document alone.
        let other = replica(&doc, 2);
        assert_eq!(text(&other), back.bundle.document);
        // and loading that text again changes nothing.
        let again = LoopDoc::from_bundle(&back.bundle, 3).unwrap();
        assert_eq!(text(&again), back.bundle.document);
        let revision = doc.snapshot().expect("a valid document is a revision");
        assert_eq!(revision.digest, original.compile().unwrap().digest);
        assert_eq!(revision.bundle, back.bundle);
    }
    let header = text(&LoopDoc::from_bundle(&bundle(SMALL), 1).unwrap());
    assert!(header.starts_with("# A header comment that is kept.\n"));
}

#[test]
fn an_edit_becomes_an_update_that_another_replica_applies() {
    let first = LoopDoc::from_bundle(&bundle(SMALL), 1).unwrap();
    let second = replica(&first, 2);
    let applied = first
        .apply_edits(
            &ops(r#"[
                {"op": "set", "path": "tasks.implement.repair.attempts", "value": 2},
                {"op": "insert", "task": {"name": "review", "task": "Review it."}, "after": "implement"},
                {"op": "insert", "task": {"name": "lint", "task": "Lint {{ item.path }}."}, "into": "sweep"},
                {"op": "move", "task": "lint", "before": "tidy"},
                {"op": "rename", "task": "plan", "to": "design"}
            ]"#),
            None,
        )
        .expect("the edit compiles");
    assert_eq!(applied.edited.summary.added, ["lint", "review"]);
    second.apply_update(&applied.update).unwrap();
    assert_eq!(text(&second), text(&first));
    let part = second.to_bundle().bundle.compile().unwrap().plan;
    assert!(part.task_digests.contains_key("design"));
    assert!(part.task_digests.contains_key("review"));
    assert!(text(&second).contains("{{ tasks.design.output }}"));
    let written = text(&second);
    let order: Vec<&str> = written
        .lines()
        .filter_map(|l| l.trim().strip_prefix("- name: "))
        .collect();
    assert_eq!(
        order,
        ["design", "implement", "review", "sweep", "lint", "tidy"]
    );

    // An edit whose result does not compile changes nothing and sends nothing.
    let before = first.state_vector();
    let refused = first.apply_edits(
        &ops(r#"[{"op": "set", "path": "tasks.implement.verify", "value": ["missing"]}]"#),
        None,
    );
    assert!(refused.is_err());
    assert_eq!(first.state_vector(), before);
}

#[test]
fn concurrent_edits_from_two_replicas_converge_in_any_order() {
    let seed = LoopDoc::from_bundle(&bundle(SMALL), 1).unwrap();
    let ada = replica(&seed, 2);
    let bob = replica(&seed, 3);
    // Both change the same instruction, at its two ends, and other things.
    let a = ada
        .apply_edits(
            &ops(r#"[
                {"op": "set", "path": "tasks.plan.task", "value": "First read the issue. Plan the change carefully, then list the files."},
                {"op": "set", "path": "gates.test.timeout", "value": 60}
            ]"#),
            None,
        )
        .unwrap()
        .update;
    let b = bob
        .apply_edits(
            &ops(r#"[
                {"op": "set", "path": "tasks.plan.task", "value": "Plan the change carefully, then list the files and their tests."},
                {"op": "insert", "task": {"name": "lint", "task": "Lint {{ item.path }}."}, "into": "sweep"}
            ]"#),
            None,
        )
        .unwrap()
        .update;
    ada.apply_update(&b).unwrap();
    bob.apply_update(&a).unwrap();
    let late = LoopDoc::with_client_id(4);
    for update in [&b, &a, &seed.diff(&[]).unwrap(), &b] {
        late.apply_update(update).unwrap();
    }
    let merged = text(&ada);
    assert_eq!(text(&bob), merged);
    assert_eq!(text(&late), merged);
    assert!(
        merged.contains(
            "First read the issue. Plan the change carefully, then list the files and their tests."
        ),
        "both edits of one instruction are kept, character by character:\n{merged}"
    );
    assert!(merged.contains("timeout: 60"));
    assert!(ada.validate().errors.is_empty());
    assert!(ada
        .to_bundle()
        .bundle
        .compile()
        .unwrap()
        .plan
        .task_digests
        .contains_key("lint"));
}

#[test]
fn a_merge_that_makes_the_document_invalid_is_kept_and_reports_its_paths() {
    let seed = LoopDoc::from_bundle(&bundle(SMALL), 1).unwrap();
    let ada = replica(&seed, 2);
    let bob = replica(&seed, 3);
    // Ada removes the gate and its use; Bob makes another task use it. Each
    // edit compiles on its own; together they do not.
    let a = ada
        .apply_edits(
            &ops(r#"[
                {"op": "remove", "path": "tasks.implement.verify"},
                {"op": "remove", "path": "gates.test"}
            ]"#),
            None,
        )
        .unwrap()
        .update;
    let b = bob
        .apply_edits(
            &ops(r#"[{"op": "set", "path": "tasks.plan.verify", "value": ["test"]}]"#),
            None,
        )
        .unwrap()
        .update;
    ada.apply_update(&b).unwrap();
    bob.apply_update(&a).unwrap();
    assert_eq!(text(&ada), text(&bob));
    let validation = ada.validate();
    assert!(
        validation.errors.iter().any(|e| e.path == "tasks.plan"),
        "{:?}",
        validation.errors
    );
    assert!(
        ada.snapshot().is_err(),
        "an invalid document is no revision"
    );

    // Ada removes the loop while Bob adds to its body: the added task has
    // lost its place. It is shown at the end of the workflow and reported.
    let ada = replica(&seed, 5);
    let bob = replica(&seed, 6);
    let a = ada
        .apply_edits(&ops(r#"[{"op": "remove", "path": "tasks.sweep"}]"#), None)
        .unwrap()
        .update;
    let b = bob
        .apply_edits(
            &ops(
                r#"[{"op": "insert", "task": {"name": "lint", "task": "Lint."}, "into": "sweep"}]"#,
            ),
            None,
        )
        .unwrap()
        .update;
    ada.apply_update(&b).unwrap();
    bob.apply_update(&a).unwrap();
    assert_eq!(text(&ada), text(&bob));
    let validation = bob.validate();
    assert!(
        validation.errors.iter().any(|e| e.path == "tasks.lint"),
        "{:?}",
        validation.errors
    );
    assert!(validation.document.contains("name: lint"));
    // A person fixes it with an ordinary edit, which places it for good.
    let fixed = bob
        .apply_edits(
            &ops(r#"[{"op": "move", "task": "lint", "after": "plan"}]"#),
            None,
        )
        .unwrap();
    ada.apply_update(&fixed.update).unwrap();
    assert!(
        ada.validate().errors.is_empty(),
        "{:?}",
        ada.validate().errors
    );
    assert!(ada.snapshot().is_ok());
}
