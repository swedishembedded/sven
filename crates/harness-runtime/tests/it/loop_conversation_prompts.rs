// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 AWR-1, FLD-6): what each loop prompt of a conversation
//! step says about where the loop is, and the fill turn that precedes a step
//! about to read a field that has no value. Driven like `loop_conversation`.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::json;
use sven_harness_runtime::HarnessState;

use crate::loop_conversation::{done, ended, fill, inputs, turn, Run, PLAN};

/// Spec AWR-1: each loop prompt begins with a header of at most 12 lines:
/// the loop's name, "step n of m", the step's title, "item k of j" and its
/// id for an item, the `done` text, and the titles of the step before and
/// the two after.
#[test]
fn every_loop_prompt_begins_with_a_header_that_says_where_the_loop_is() {
    let plan = PLAN.replace(
        "    task: \"List every file that uses the old logger. Set the field `files`.\"",
        "    task: \"List every file that uses the old logger. Set the field `files`.\"\n    done: The field files holds every file that uses the old logger.",
    );
    let mut run = Run::begin_with(&plan, inputs());
    let first = run.request()["instruction"].as_str().unwrap().to_string();
    let header: Vec<&str> = first.lines().take_while(|l| !l.is_empty()).collect();
    assert!(header.len() <= 12, "{header:?}");
    let text = header.join("\n");
    for want in [
        "refactor-each-file",
        "step 1 of 4",
        "List the files",
        "done: The field files holds every file",
        "next: Check for missed files; Refactor each file",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
    assert!(!text.contains("before:"), "the first step has none: {text}");
    // In an item of the for-each: the step, the item and the one before.
    run.send(ended(
        "listed",
        true,
        vec![fill("files", json!(["a.rs", "b.rs"])), done("two")],
    ));
    run.send(ended("none missed", true, vec![done("no other file")]));
    let item = run.request()["instruction"].as_str().unwrap().to_string();
    let text = item
        .lines()
        .take_while(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    for want in [
        "step 3 of 4",
        "Refactor each file",
        "item 1 of 2: `a.rs`",
        "before: Check for missed files",
        "next: Validate the whole system",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
}

const READS: &str = r#"
api_version: "2"
name: reads
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
variables:
  seed: { type: string, description: "A seed the person gave earlier" }
workflow:
  - name: use
    task: "Use the seed."
    vars: { seed: read }
"#;

/// Spec FLD-6: a step about to read a field that has no value asks for it in
/// one fill turn before its own prompt; what is found is used, what is not
/// found blocks the step with the field named.
#[test]
fn a_step_about_to_read_an_empty_field_earns_a_fill_turn_before_its_own_prompt() {
    let mut run = Run::begin_with(READS, json!({}));
    assert_eq!(run.only_ask(), turn("fill", "use", None));
    assert!(run.request()["instruction"]
        .as_str()
        .unwrap()
        .contains("seed"));
    let answer = json!({"values": {"seed": {"value": "abc", "where": "the chat"}},
                        "cannot_find": []});
    run.send(ended(&answer.to_string(), false, vec![]));
    assert_eq!(run.only_ask(), turn("step", "use", None));
    assert_eq!(run.run_state()["facts"]["var_seed"], "abc");
    run.send(ended("used it", true, vec![done("the seed was used")]));
    assert_eq!(run.state, HarnessState::Completed);
}

#[test]
fn a_field_that_cannot_be_found_blocks_the_step_that_reads_it_by_name() {
    let mut run = Run::begin_with(READS, json!({}));
    let answer = json!({"values": {"seed": {"value": null, "where": ""}},
                        "cannot_find": ["seed"]});
    run.send(ended(&answer.to_string(), false, vec![]));
    assert_eq!(run.state, HarnessState::Blocked);
    assert_eq!(
        run.run_state()["blocked"]["reason"],
        "needs a value for seed"
    );
}

#[test]
fn a_field_that_has_its_value_is_read_with_no_fill_turn() {
    let yaml = READS.replace(
        "workflow:",
        "workflow:\n  - name: set\n    task: \"Set the seed.\"\n    vars: { seed: required }",
    );
    let mut run = Run::begin_with(&yaml, json!({}));
    assert_eq!(run.only_ask(), turn("step", "set", None));
    run.send(ended(
        "set",
        true,
        vec![fill("seed", json!("abc")), done("the seed is set")],
    ));
    assert_eq!(run.only_ask(), turn("step", "use", None));
}
