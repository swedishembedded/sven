// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a command task performs work with a trusted command instead of a
//! model turn. It runs like a command gate (in the workspace, judged by its
//! exit status), its typed result is the task's output that later tasks
//! read, and a non-zero exit fails the task's attempt so that its repair
//! turns and `on_failure` apply.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in mixing scripted build steps
//! and agent work in one reviewable program then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use sven_model::{MessageContent, ResponseEvent, Role};
use sven_model_mock::CallbackProvider;
use sven_sdk::{Engine, HarnessRun, RunOptions};

const BUILD: &str = r#"
api_version: "2"
name: build
execution: { limits: { model_turns: 4 } }
on_failure: return
workflow:
  - name: compile
    command:
      run: |
        test -f source.txt
        echo "built $(cat source.txt)"
  - name: report
    task: "Report on the build: {{ tasks.compile.output.stdout }}"
outputs:
  log: { type: string, value: "{{ tasks.compile.output.stdout }}" }
  exit: { type: json, value: "{{ tasks.compile.output.exit_code }}" }
"#;

/// An engine whose model answers `done` and remembers the last user message.
fn engine(seen: &Arc<Mutex<Vec<String>>>) -> Engine {
    let seen = Arc::clone(seen);
    Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(move |request| {
            if let Some(text) = request
                .messages
                .iter()
                .rev()
                .find(|m| m.role == Role::User)
                .and_then(|m| match &m.content {
                    MessageContent::Text(t) => Some(t.clone()),
                    _ => None,
                })
            {
                seen.lock().unwrap().push(text);
            }
            vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done]
        })) as Arc<_>)
        .build()
        .expect("an engine builds")
}

async fn finish(run: &mut HarnessRun) -> Value {
    let outcome = tokio::time::timeout(Duration::from_secs(60), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    match outcome.result {
        Some(Ok(value)) => value,
        other => panic!("no returned value: {other:?}"),
    }
}

#[tokio::test]
async fn a_command_task_does_the_work_and_later_tasks_read_its_result() {
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("source.txt"), "v1").unwrap();
    let seen = Arc::default();
    let mut run = engine(&seen)
        .load_harness_from_str(BUILD)
        .expect("loads")
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap();
    let value = finish(&mut run).await;
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["log"].as_str().map(str::trim), Some("built v1"));
    assert_eq!(value["exit"], 0);
    let asked = seen.lock().unwrap().clone();
    assert_eq!(asked.len(), 1, "only the report task asks the model");
    assert!(asked[0].contains("built v1"), "{asked:?}");
}

#[tokio::test]
async fn a_failed_command_fails_the_attempt_and_its_repair_turn_can_fix_it() {
    // Without the file the command fails; with on_failure: return the run
    // returns that failure instead of a result.
    let workspace = tempfile::tempdir().unwrap();
    let seen = Arc::default();
    let mut run = engine(&seen)
        .load_harness_from_str(BUILD)
        .expect("loads")
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap();
    let value = finish(&mut run).await;
    assert_eq!(value["status"], "failed", "{value}");
    assert_eq!(value["failure"]["code"], "gate_failed", "{value}");
    assert!(seen.lock().unwrap().is_empty(), "no model turn ran");

    // With a repair, the agent is asked to fix what the command reported, and
    // the command runs again.
    let repaired = BUILD.replace(
        "        echo \"built $(cat source.txt)\"\n",
        "        echo \"built $(cat source.txt)\"\n    repair: { attempts: 1 }\n",
    );
    let workspace = tempfile::tempdir().unwrap();
    let path = workspace.path().join("source.txt");
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let fixer = Arc::clone(&seen);
    let engine = Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(move |request| {
            // The repair turn "fixes" the workspace.
            let _ = std::fs::write(&path, "v2");
            let last = request
                .messages
                .iter()
                .rev()
                .find(|m| m.role == Role::User)
                .and_then(|m| match &m.content {
                    MessageContent::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap_or_default();
            fixer.lock().unwrap().push(last);
            vec![
                ResponseEvent::TextDelta("fixed".into()),
                ResponseEvent::Done,
            ]
        })) as Arc<_>)
        .build()
        .unwrap();
    let mut run = engine
        .load_harness_from_str(&repaired)
        .expect("loads")
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap();
    let value = finish(&mut run).await;
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["log"].as_str().map(str::trim), Some("built v2"));
    let asked = seen.lock().unwrap().clone();
    assert!(
        asked[0].contains("exited with status 1"),
        "the repair turn is told what failed: {asked:?}"
    );
}
