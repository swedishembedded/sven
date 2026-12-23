// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: every authored task of a compiled plan has a stable id (its name)
//! and a digest of its definition, so a later revision can tell which tasks
//! are unchanged; the digest of the whole plan is what it always was.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in evolving long-running agent
//! programs without repeating finished work then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::BTreeMap;

use sven_harness_spec::{compile_str, HarnessBundle};

const DOC: &str = r#"
api_version: "2"
name: digests
execution:
  limits: { model_turns: 20 }
agent:
  instructions: Be brief.
gates:
  test: { command: [sh, test.sh], timeout: 30 }
  lint: { command: [sh, lint.sh], timeout: 30 }
workflow:
  - name: plan
    task: Plan the change.
  - name: implement
    task: "Implement {{ tasks.plan.output }}."
    verify: [test]
    repair: { attempts: 1 }
  - name: sweep
    for_each: { source: { input: items }, max_items: 4 }
    do:
      - name: fix
        task: "Fix {{ item }}."
        verify: [lint]
inputs:
  items: json
"#;

fn digests(yaml: &str) -> BTreeMap<String, String> {
    compile_str(yaml).expect("compiles").task_digests
}

#[test]
fn every_authored_task_has_a_digest_under_its_name() {
    let names: Vec<String> = digests(DOC).into_keys().collect();
    assert_eq!(names, ["fix", "implement", "plan", "sweep"]);
}

#[test]
fn a_task_digest_changes_only_with_what_the_task_is() {
    let before = digests(DOC);
    // Order of keys, formatting and the order of other tasks are not part of
    // a task's definition.
    let reformatted = DOC.replace(
        "test: { command: [sh, test.sh], timeout: 30 }",
        "test:\n    timeout: 30\n    command: [sh, test.sh]",
    );
    assert_eq!(digests(&reformatted), before);

    // A changed prompt changes that task, and the loop that holds it.
    let changed = digests(&DOC.replace("Fix {{ item }}.", "Repair {{ item }}."));
    assert_ne!(changed["fix"], before["fix"]);
    assert_ne!(changed["sweep"], before["sweep"]);
    assert_eq!(changed["plan"], before["plan"]);
    assert_eq!(changed["implement"], before["implement"]);

    // A gate is part of the definition of each task that runs it.
    let gate = digests(&DOC.replace("[sh, test.sh]", "[sh, test.sh, --all]"));
    assert_ne!(gate["implement"], before["implement"]);
    assert_eq!(gate["plan"], before["plan"]);
    assert_eq!(gate["fix"], before["fix"]);

    // The agent every task runs as is part of every task.
    let agent = digests(&DOC.replace("Be brief.", "Be thorough."));
    assert!(before.iter().all(|(name, digest)| agent[name] != *digest));
}

#[test]
fn a_use_task_digest_pins_what_it_imports() {
    let main = r#"
api_version: "2"
name: main
execution:
  limits: { model_turns: 20 }
imports:
  review: ./review.yaml
workflow:
  - name: change
    task: Describe a change.
  - name: reviewed
    use: review
    with: { subject: "{{ tasks.change.output }}" }
"#;
    let review = |prompt: &str| {
        format!(
            "api_version: \"2\"\nname: reviewer\ninputs:\n  subject: string\nexecution:\n  limits: {{ model_turns: 4 }}\nworkflow:\n  \
             - name: judge\n    task: \"{prompt} {{{{ inputs.subject }}}}\"\n"
        )
    };
    let compile = |text: String| {
        HarnessBundle {
            document: main.to_string(),
            imports: BTreeMap::from([("review.yaml".to_string(), text)]),
            ..HarnessBundle::default()
        }
        .compile()
        .expect("compiles")
        .plan
        .task_digests
    };
    let a = compile(review("Judge:"));
    let b = compile(review("Review:"));
    assert_ne!(a["reviewed"], b["reviewed"]);
    assert_eq!(a["change"], b["change"]);
}

#[test]
fn the_plan_digest_is_what_earlier_releases_computed() {
    // Recorded with the compiler before task digests existed: carrying them
    // must not move any pinned plan, checkpoint or recording.
    let plan = compile_str(
        "api_version: \"2\"\nname: pinned\nexecution:\n  limits: { model_turns: 2 }\nworkflow:\n  - name: only\n    task: Say hello.\n",
    )
    .expect("compiles");
    assert_eq!(
        plan.digest,
        "9e6312a5d5e798db721a3f37208ab1142e9eae3d5626b49a0bd2187dbd189ee9"
    );
}
