// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 JRN-6, section 13): the outline the host writes with each
//! accepted revision names each step's title, kind and context, and the
//! fields and steps it reads and sets, so a surface marks stale steps from the
//! journal alone.
//!
//! Swedish Embedded AB implements solutions for showing a person the plan an
//! agent follows, step by step, for its clients. If your team needs expertise
//! in readable agent plans then you can procure our services by sending an
//! email to info@swedishembedded.com.

use sven_sdk::{loop_outline, parse_revision};
use sven_vocab::loop_plan::{StepContext, StepKind};

const PLAN: &str = r#"
api_version: "2"
name: refactor-each-file
agent: { context: conversation }
execution: { limits: { steps: 400, model_turns: 100, tool_calls: 100 } }
inputs:
  instruction: { type: string, description: "What to change" }
  test_command: { type: string, default: "cargo test" }
variables:
  files: { type: json, description: "Paths to refactor, as a JSON array" }
workflow:
  - name: list
    description: List the files
    task: "List every file that uses the old logger.\nSet the field `files`."
    vars: { files: required }
  - name: each
    description: Refactor each file
    for_each: { source: { variable: files } }
    do:
      - name: refactor
        task: "Apply this instruction to {{ item }}: {{ inputs.instruction }}"
      - name: test
        context: own
        command: "{{ inputs.test_command }}"
        repair: { attempts: 2 }
"#;

#[test]
fn the_outline_lists_each_step_with_what_it_reads_and_sets() {
    let outline = loop_outline(&parse_revision(PLAN).unwrap()).expect("compiles");
    assert_eq!(outline.name, "refactor-each-file");
    let names: Vec<&str> = outline.steps.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["list", "each"]);
    let list = &outline.steps[0];
    assert_eq!(list.title, "List the files");
    assert_eq!(list.kind, StepKind::Message);
    assert_eq!(list.line, "List every file that uses the old logger.");
    assert_eq!(list.context, StepContext::Conversation);
    assert_eq!(list.sets_fields, ["files"]);
    let each = &outline.steps[1];
    assert_eq!(each.kind, StepKind::ForEach);
    assert_eq!(each.line, "for each of files");
    assert_eq!(each.reads_fields, ["files"], "the list it runs over");
    let body: Vec<(&str, StepKind, StepContext)> = each
        .body
        .iter()
        .map(|s| (s.name.as_str(), s.kind, s.context))
        .collect();
    assert_eq!(
        body,
        [
            ("refactor", StepKind::Message, StepContext::Conversation),
            ("test", StepKind::Command, StepContext::Own),
        ]
    );
    assert_eq!(each.body[0].reads_fields, ["instruction"]);
    assert_eq!(each.body[1].line, "{{ inputs.test_command }}");
}

#[test]
fn the_outline_lists_the_fields_with_their_descriptions_and_which_are_required() {
    let outline = loop_outline(&parse_revision(PLAN).unwrap()).expect("compiles");
    let field = |name: &str| outline.fields.iter().find(|f| f.name == name).unwrap();
    assert!(field("instruction").required);
    assert!(!field("test_command").required);
    assert_eq!(
        field("files").description,
        "Paths to refactor, as a JSON array"
    );
}
