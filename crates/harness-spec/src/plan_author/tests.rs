// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;

use super::*;
use crate::plan_template::{leftover_literals, loop_yaml, template_of, Leftover};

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

const SPECIFIC: &str = r#"
name: specific
inputs:
  instruction: { type: string, description: "What to do to each file" }
  count: { type: number, description: "How many" }
workflow:
  - name: work
    task: "Move the parser state into ParseCtx for every file."
  - name: test
    command: "cargo test"
"#;

fn filled() -> BTreeMap<String, serde_json::Value> {
    BTreeMap::from([(
        "instruction".to_string(),
        json!("Move the parser state into ParseCtx"),
    )])
}

/// Spec SAV-6: a filled plan copies to one document that compiles, with each
/// value written as its input's value and the others declared as before.
#[test]
fn a_filled_plan_copies_as_a_document_that_compiles_with_the_values_as_its_inputs() {
    let bundle = compose(SPECIFIC).unwrap_or_else(|p| panic!("{}", describe(&p)));
    let fills = BTreeMap::from([
        ("instruction".to_string(), json!("use ParseCtx")),
        ("count".to_string(), json!(3)),
    ]);
    let text = loop_yaml(&bundle, &fills).unwrap_or_else(|p| panic!("{}", describe(&p)));
    let copy = HarnessBundle {
        document: text.clone(),
        ..HarnessBundle::default()
    };
    let plan = copy.compile().expect("the copy compiles").plan;
    let inputs = plan.inputs.expect("inputs");
    assert_eq!(inputs["instruction"].default, Some(json!("use ParseCtx")));
    assert_eq!(inputs["count"].default, Some(json!(3)));
    // An unfilled field stays a declared input.
    let half = loop_yaml(&bundle, &BTreeMap::from([("count".to_string(), json!(3))])).unwrap();
    let plan = HarnessBundle {
        document: half,
        ..HarnessBundle::default()
    }
    .compile()
    .unwrap()
    .plan;
    assert_eq!(plan.inputs.unwrap()["instruction"].default, None);
    // A value its input refuses is a problem, not a copy.
    let bad = loop_yaml(
        &bundle,
        &BTreeMap::from([("count".to_string(), json!("many"))]),
    );
    assert!(bad.is_err());
}

/// Spec SAV-7: a leftover literal is refused, named with its step; with
/// nothing left the template keeps no value; the person can keep a literal.
#[test]
fn a_template_refuses_a_leftover_literal_names_it_and_drops_every_filled_value() {
    let bundle = compose(SPECIFIC).unwrap();
    let problems = template_of(&bundle, &filled(), false).unwrap_err();
    let text = describe(&problems);
    assert!(
        text.contains("step `work`") && text.contains("Move the parser state into ParseCtx"),
        "{text}"
    );
    assert!(text.contains("instruction"), "names the field: {text}");
    // Kept on purpose.
    assert!(template_of(&bundle, &filled(), true).is_ok());
    // Generic: the prompt names the input, so the template saves with no value.
    let generic = edited(
        &bundle,
        &[json!({"op": "change", "step": "work",
                 "with": "task: \"Do this for every file: {{ inputs.instruction }}\""})],
    );
    let mut fills = filled();
    fills.insert("count".into(), json!(7));
    let template =
        template_of(&generic, &fills, false).unwrap_or_else(|p| panic!("{}", describe(&p)));
    assert!(
        !template.document.contains("ParseCtx"),
        "{}",
        template.document
    );
    assert!(template.compile().is_ok());
    // A default that came from a fill goes; a declared one stays.
    let with_defaults = loop_yaml(&generic, &fills).unwrap();
    let reopened = HarnessBundle {
        document: with_defaults,
        ..HarnessBundle::default()
    };
    let again = template_of(&reopened, &fills, false).unwrap();
    assert!(!again.document.contains("ParseCtx") && !again.document.contains("default: 7"));
}

/// Spec SAV-7 rule 2, as data: the literals a step still holds, each with its
/// step and the field it is the value of, for a surface that offers "Make
/// generic" (the same check as `template_of`, without its prose).
#[test]
fn the_leftover_literals_name_the_step_the_field_and_the_literal() {
    let bundle = compose(SPECIFIC).unwrap();
    let found = leftover_literals(&bundle, &filled()).unwrap();
    assert!(
        found.iter().any(|l: &Leftover| l.step == "work"
            && l.field == "instruction"
            && l.literal.contains("Move the parser state into ParseCtx")),
        "{found:?}"
    );
    assert!(leftover_literals(&bundle, &BTreeMap::new())
        .unwrap()
        .is_empty());
}
