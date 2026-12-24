// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a compiled plan names where the walk enters and leaves each
//! authored task, and which tasks run inside a loop, so a run can be stopped
//! between tasks and a task skipped or settled as a whole.
//!
//! Swedish Embedded AB implements solutions for continuing long agent work
//! after its definition changed for its clients. If your team needs expertise
//! in resumable, verifiable agent workflows then you can procure our services
//! by sending an email to info@swedishembedded.com.

use sven_harness_spec::compile_str;

const DOC: &str = r#"
api_version: "2"
name: tasks
inputs: { go: { type: boolean, required: false }, items: { type: json } }
execution: { limits: { model_turns: 20 } }
gates:
  test: { command: ["true"], timeout: 10 }
workflow:
  - name: a
    task: Say A.
    when: inputs.go
    verify: [test]
    repair: { attempts: 1 }
  - name: l
    for_each: { source: { input: items }, max_items: 4 }
    do:
      - name: m
        task: M
  - name: b
    task: B
"#;

#[test]
fn each_task_has_one_way_in_and_one_way_out() {
    let plan = compile_str(DOC).expect("compiles");
    assert_eq!(plan.task_entry("a"), Some("a__when"));
    assert_eq!(plan.task_exit("a"), plan.task_entry("l"));
    assert_eq!(plan.task_exit("l"), plan.task_entry("b"));
    assert_eq!(plan.task_exit("b"), Some("complete"));
    let loops = plan.loop_tasks();
    assert!(loops.contains("l") && loops.contains("m") && !loops.contains("a"));
    assert!(plan.between_tasks("a__when"));
    assert!(!plan.between_tasks("a__work"));
    assert!(!plan.between_tasks(plan.task_entry("m").unwrap()));
    assert!(plan.between_tasks("complete"));
}
