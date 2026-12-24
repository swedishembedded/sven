// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a task skipped by its `when` does nothing, so it publishes nothing
//! and the run goes on; a task that ran hands its files to the host.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in turning long-running agent
//! work into reviewable, resumable programs then you can procure our services
//! by sending an email to info@swedishembedded.com.

use crate::common;

use common::{drive, start};
use serde_json::json;
use sven_harness_runtime::{HarnessRunState, HarnessState, TraceRecord};
use sven_harness_spec::DIGEST_TOOL;
use sven_hsm::{Effect, Event};

const DOC: &str = r#"
api_version: "2"
name: publishing
inputs: { changed: boolean }
execution: { limits: { model_turns: 1 } }
workflow:
  - name: probe
    command: [sh, -c, 'true']
  - name: build
    when: inputs.changed
    command: [sh, -c, 'echo built > report.md']
    publish: [report.md]
"#;

/// Answers every tool call the run makes until it ends, as a host would:
/// commands exit 0 and the digest tool names each file it was asked for.
/// Returns the digest requests seen and the final state.
fn run_to_end(changed: bool) -> (Vec<serde_json::Value>, HarnessState, HarnessRunState) {
    let (mut m, mut ctx, mut state) = start(DOC, json!({ "changed": changed }));
    let mut fx: Vec<Effect> = m.step_effect().into_iter().collect();
    let mut digests = Vec::new();
    for _ in 0..50 {
        if state.is_terminal() {
            break;
        }
        let Some((call_id, name, args)) = fx.iter().find_map(|e| match e {
            Effect::CallTool {
                call_id,
                name,
                args,
                ..
            } => Some((*call_id, name.clone(), args.clone())),
            _ => None,
        }) else {
            panic!("the run is waiting for something other than a tool: {fx:?}");
        };
        let observation = if name == DIGEST_TOOL {
            digests.push(args.clone());
            let groups = args["groups"].as_object().expect("groups");
            let answer: serde_json::Map<String, serde_json::Value> = groups
                .keys()
                .map(|path| (path.clone(), json!("sha256:00")))
                .collect();
            serde_json::Value::Object(answer).to_string()
        } else {
            json!({"exit_code": 0, "timed_out": false, "error": null, "stdout": "", "stderr": ""})
                .to_string()
        };
        fx = drive(
            &mut m,
            &mut ctx,
            &mut state,
            Event::ToolSucceeded {
                call_id,
                observation: observation.into(),
            },
        );
    }
    (digests, state, HarnessRunState::load(&ctx))
}

fn published(run: &HarnessRunState) -> Vec<&str> {
    run.trace
        .iter()
        .filter_map(|record| match record {
            TraceRecord::Published { task, .. } => Some(task.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_task_skipped_by_its_when_publishes_nothing_and_the_run_completes() {
    let (digests, state, run) = run_to_end(false);
    assert_eq!(state, HarnessState::Completed);
    assert!(digests.is_empty(), "no file is digested: {digests:?}");
    assert!(published(&run).is_empty());
    assert_eq!(run.facts["stop_build"], json!("skipped"));
}

#[test]
fn a_task_that_ran_publishes_its_files() {
    let (digests, state, run) = run_to_end(true);
    assert_eq!(state, HarnessState::Completed);
    assert_eq!(digests.len(), 1);
    assert_eq!(published(&run), ["build"]);
}
