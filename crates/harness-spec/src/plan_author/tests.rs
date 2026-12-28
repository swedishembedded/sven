// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeSet;

use serde_json::json;

use super::*;

const PLAN: &str = r#"
name: refactor
variables:
  files: { type: json, description: "Paths to refactor, as a JSON array" }
workflow:
  - name: list
    description: List the files
    task: "List the files. Set the field `files`."
    vars: { files: required }
  - name: each
    description: Refactor each file
    for_each: { source: { variable: files } }
    do:
      - name: refactor
        task: "Refactor {{ item }}"
      - name: test
        command: "cargo test"
        repair: { attempts: 3 }
  - name: wrap
    task: "Summarise."
"#;

fn plan() -> HarnessBundle {
    compose(PLAN).unwrap_or_else(|p| panic!("{}", describe(&p)))
}

fn sets(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_string()).collect()
}

fn standing<'a>(
    protected: &'a BTreeSet<String>,
    started: &'a BTreeSet<String>,
    turn: Turn,
) -> Standing<'a> {
    Standing {
        protected,
        started,
        turn,
    }
}

fn edited(bundle: &HarnessBundle, ops: &[serde_json::Value]) -> HarnessBundle {
    let ops = edit_ops(ops, bundle).unwrap_or_else(|p| panic!("{}", describe(&p)));
    let done = crate::edit::apply_edits(bundle, &ops, None).expect("applies");
    HarnessBundle {
        document: done.document,
        ..bundle.clone()
    }
}

#[test]
fn the_compact_document_gets_what_a_loop_in_a_conversation_always_has() {
    let bundle = plan();
    assert!(bundle.document.contains("api_version"));
    assert!(bundle.document.contains("context: conversation"));
    assert_eq!(
        step_names(&bundle),
        ["list", "each", "refactor", "test", "wrap"]
    );
}

#[test]
fn a_field_without_a_description_is_refused_naming_the_field() {
    let text = PLAN.replace(
        "{ type: json, description: \"Paths to refactor, as a JSON array\" }",
        "{ type: json }",
    );
    let problems = compose(&text).unwrap_err();
    assert!(
        problems[0].argument.contains("variables.files"),
        "{problems:?}"
    );
    assert!(problems[0].message.contains("description"));
}

#[test]
fn a_for_each_inside_a_for_each_is_refused_in_plain_words() {
    let text = PLAN.replace(
        "      - name: test\n",
        "      - name: inner\n        for_each: { source: { variable: files } }\n        do:\n          - { name: x, task: y }\n      - name: test\n",
    );
    let problems = compose(&text).unwrap_err();
    assert!(
        describe(&problems).contains("inside a for-each"),
        "{problems:?}"
    );
}

#[test]
fn a_plan_of_more_than_200_steps_is_refused() {
    let steps: String = (0..201)
        .map(|i| format!("  - {{ name: s{i}, task: go }}\n"))
        .collect();
    let problems = compose(&format!("name: big\nworkflow:\n{steps}")).unwrap_err();
    assert!(describe(&problems).contains("at most 200"), "{problems:?}");
}

#[test]
fn a_document_that_does_not_compile_is_refused_with_its_path() {
    let problems = compose("name: x\nworkflow:\n  - { name: a }\n").unwrap_err();
    assert!(problems[0].argument.starts_with("document"), "{problems:?}");
}

#[test]
fn operations_name_steps_by_name_and_an_unknown_name_lists_the_steps() {
    let bundle = plan();
    let after = edited(
        &bundle,
        &[
            json!({"op": "add", "step": "lint", "with": "task: Lint it", "after": "list"}),
            json!({"op": "change", "step": "wrap", "with": "task: Summarise in one line."}),
            json!({"op": "move", "step": "wrap", "before": "list"}),
        ],
    );
    assert_eq!(
        step_names(&after),
        ["wrap", "list", "lint", "each", "refactor", "test"]
    );
    let problems = edit_ops(&[json!({"op": "remove", "step": "tset"})], &bundle).unwrap_err();
    assert_eq!(problems[0].argument, "ops[0].step");
    assert!(problems[0].message.contains("test"), "{problems:?}");
    let problems = edit_ops(&[json!({"op": "add", "with": "task: x"})], &bundle).unwrap_err();
    assert_eq!(problems[0].argument, "ops[0].step");
}

#[test]
fn a_loop_turn_cannot_remove_or_change_a_protected_step_but_can_add_and_change_its_own() {
    let bundle = plan();
    let none = BTreeSet::new();
    let protected = sets(&["wrap"]);
    let removal = edited(&bundle, &[json!({"op": "remove", "step": "wrap"})]);
    let verdict = judge(
        &bundle,
        &removal,
        &BTreeSet::new(),
        &standing(&protected, &none, Turn::Loop),
    );
    assert!(
        describe(&verdict.refused).contains("protected"),
        "{verdict:?}"
    );
    // The command step is protected whoever wrote it.
    let weaker = edited(&bundle, &[json!({"op": "remove", "step": "test"})]);
    let verdict = judge(
        &bundle,
        &weaker,
        &BTreeSet::new(),
        &standing(&none, &none, Turn::Loop),
    );
    assert!(!verdict.refused.is_empty());
    // Adding a step and changing an unprotected step is allowed.
    let fine = edited(
        &bundle,
        &[
            json!({"op": "add", "step": "extra", "with": "task: more", "after": "wrap"}),
            json!({"op": "change", "step": "list", "with": "task: List again."}),
        ],
    );
    let verdict = judge(
        &bundle,
        &fine,
        &BTreeSet::new(),
        &standing(&none, &none, Turn::Loop),
    );
    assert_eq!(verdict, Judgement::default());
}

#[test]
fn a_persons_turn_needs_approval_to_remove_or_weaken_but_not_to_reword() {
    let bundle = plan();
    let none = BTreeSet::new();
    let protected = sets(&["wrap"]);
    let st = standing(&protected, &none, Turn::Person);
    let removal = edited(&bundle, &[json!({"op": "remove", "step": "wrap"})]);
    let verdict = judge(&bundle, &removal, &BTreeSet::new(), &st);
    assert!(verdict.refused.is_empty());
    assert_eq!(verdict.needs_approval, ["remove the step `wrap`"]);
    let lower = edited(
        &bundle,
        &[json!({"op": "change", "step": "test", "with": "repair: { attempts: 1 }"})],
    );
    assert_eq!(
        judge(&bundle, &lower, &BTreeSet::new(), &st)
            .needs_approval
            .len(),
        1
    );
    let reword = edited(
        &bundle,
        &[json!({"op": "change", "step": "wrap", "with": "task: Another prompt."})],
    );
    assert_eq!(
        judge(&bundle, &reword, &BTreeSet::new(), &st),
        Judgement::default()
    );
}

#[test]
fn a_step_that_started_cannot_be_changed_by_anyone() {
    let bundle = plan();
    let none = BTreeSet::new();
    let started = sets(&["list"]);
    let changed = edited(
        &bundle,
        &[json!({"op": "change", "step": "list", "with": "task: Other."})],
    );
    let verdict = judge(
        &bundle,
        &changed,
        &BTreeSet::new(),
        &standing(&none, &started, Turn::Person),
    );
    let text = describe(&verdict.refused);
    assert!(
        text.contains("started") && text.contains("run again"),
        "{text}"
    );
}

#[test]
fn protection_follows_who_wrote_each_step_last() {
    let model = edited(
        &plan(),
        &[json!({"op": "add", "step": "extra", "with": "task: more", "after": "wrap"})],
    );
    let reworded = edited(
        &model,
        &[json!({"op": "change", "step": "wrap", "with": "task: Changed by the model."})],
    );
    let history = [
        RevisionFact {
            document: &plan().document,
            by_person: false,
            from_source: true,
        },
        RevisionFact {
            document: &model.document,
            by_person: false,
            from_source: false,
        },
        RevisionFact {
            document: &reworded.document,
            by_person: false,
            from_source: false,
        },
    ];
    let protected = protected_by_history(history);
    assert!(
        protected.contains("list") && protected.contains("refactor"),
        "{protected:?}"
    );
    assert!(!protected.contains("extra"), "the model's own step is free");
    assert!(
        !protected.contains("wrap"),
        "a person's step the model changed is the model's last"
    );
    let by_person = protected_by_history([
        RevisionFact {
            document: &plan().document,
            by_person: false,
            from_source: false,
        },
        RevisionFact {
            document: &model.document,
            by_person: true,
            from_source: false,
        },
    ]);
    assert_eq!(by_person, sets(&["extra"]));
    assert_eq!(
        check_holders(&plan()),
        sets(&["test"]),
        "a command step is protected whoever wrote it"
    );
}
