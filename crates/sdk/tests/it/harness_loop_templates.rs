// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-014 TPL-1, TPL-2): the two templates built into sven
//! compile and run in a conversation with a scripted model. `each-item` is
//! the refactoring example (list, check the list, for each item change, test
//! and commit, then validate the whole); `plan-build-check` waits for the
//! person's approval after its plan.
//!
//! Swedish Embedded AB implements solutions for turning a process a team has
//! proven into a loop that anyone can run, with a check at each step, for its
//! clients. If your team needs expertise in repeatable agent processes then
//! you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use serde_json::{json, Value};
use sven_harness_runtime::TraceRecord;
use sven_model::{ModelProvider, ResponseEvent};
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{AgentTurns, CancelToken, Engine, RunConclusion, RunOptions};

fn template(name: &str) -> String {
    let path = format!("loops/{name}/harness.yaml");
    let bytes = sven_content::FILES
        .iter()
        .find(|(p, _)| *p == path)
        .unwrap_or_else(|| panic!("{path} is built in"))
        .1;
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn says(text: &str) -> Vec<ResponseEvent> {
    vec![ResponseEvent::TextDelta(text.into()), ResponseEvent::Done]
}

fn calls_loop(args: Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: format!("call-{args}"),
            name: "loop".into(),
            arguments: args.to_string(),
        },
        ResponseEvent::Done,
    ]
}

fn done(evidence: &str) -> Vec<ResponseEvent> {
    calls_loop(json!({"action": "report", "status": "done", "evidence": evidence}))
}

fn engine(dir: &std::path::Path, scripts: Vec<Vec<ResponseEvent>>) -> Engine {
    Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::new(scripts)) as Arc<dyn ModelProvider>)
        .project_root(dir)
        .build()
        .expect("an engine builds")
}

#[tokio::test]
async fn each_item_runs_on_a_list_of_two_items_to_its_end() {
    let dir = tempfile::tempdir().unwrap();
    assert!(std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success());
    let engine = engine(
        dir.path(),
        vec![
            calls_loop(
                json!({"action": "fill", "name": "files", "value": ["a.rs", "b.rs"], "where": "grep"}),
            ),
            done("two files match"),
            says("listed"),
            done("no other file matches"),
            says("nothing missed"),
            done("a.rs is changed"),
            says("a done"),
            done("b.rs is changed"),
            says("b done"),
        ],
    );
    let harness = engine
        .load_harness_from_str(&template("each-item"))
        .expect("the template compiles");
    let run = harness
        .start(json!({
            "criterion": "files that call the old parser",
            "instruction": "use ParseCtx",
            "test_command": "true",
            "integration_command": "true",
        }))
        .expect("starts");
    let agent = Arc::new(tokio::sync::Mutex::new(engine.agent("agent")));
    let turns = AgentTurns::for_run(agent, &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let outcome = run.execute(RunOptions::new()).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Success);
}

#[tokio::test]
async fn plan_build_check_waits_for_the_persons_approval_after_the_plan() {
    let dir = tempfile::tempdir().unwrap();
    let engine = engine(
        dir.path(),
        vec![
            done("the plan is written"),
            says("planned"),
            calls_loop(json!({"action": "report", "status": "blocked",
                "obstacle": "waiting for your approval of the plan"})),
            says("waiting"),
        ],
    );
    let harness = engine
        .load_harness_from_str(&template("plan-build-check"))
        .expect("the template compiles");
    let run = harness
        .start(json!({"goal": "add a flag", "check_command": "true"}))
        .expect("starts");
    let agent = Arc::new(tokio::sync::Mutex::new(engine.agent("agent")));
    let turns = AgentTurns::for_run(agent, &run).await;
    let mut run = run.with_conversation_turns(Arc::new(turns));
    let mut trace = run.subscribe_trace();
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let watcher = tokio::spawn(async move {
        while let Ok(record) = trace.recv().await {
            if let TraceRecord::Blocked { task, reason, .. } = record {
                stop.cancel();
                return (task.unwrap_or_default(), reason);
            }
        }
        (String::new(), String::new())
    });
    let outcome = run
        .execute(RunOptions::new().cancel(cancel))
        .await
        .expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Cancelled);
    let (task, reason) = watcher.await.unwrap();
    assert_eq!(task, "approval");
    assert!(reason.contains("approval"), "{reason}");
}

/// Spec SAV-6: a plan copied as YAML with its values filled runs by itself:
/// the engine starts it on no inputs at all and it asks for nothing.
#[tokio::test]
async fn a_filled_plan_copied_as_yaml_runs_without_asking_for_anything() {
    let dir = tempfile::tempdir().unwrap();
    let plan = sven_harness_spec::plan_author::compose(
        "name: say\ninputs:\n  word: { type: string, description: \"The word to say\" }\nworkflow:\n  - { name: say, command: \"echo {{ inputs.word }} > said.txt\" }\n",
    )
    .unwrap_or_else(|p| panic!("{}", sven_harness_spec::plan_author::describe(&p)));
    let fills = std::collections::BTreeMap::from([("word".to_string(), json!("resilience"))]);
    let text = sven_harness_spec::plan_template::loop_yaml(&plan, &fills).expect("copies");
    let engine = engine(dir.path(), Vec::new());
    let harness = engine.load_harness_from_str(&text).expect("the copy loads");
    // The unfilled plan declares the input with no value; the copy holds it.
    assert_eq!(
        plan.compile().unwrap().plan.inputs.unwrap()["word"].default,
        None
    );
    let mut run = harness.start(json!({})).expect("starts with no inputs");
    let outcome = run.execute(RunOptions::new()).await.expect("executes");
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    assert_eq!(
        std::fs::read_to_string(dir.path().join("said.txt"))
            .unwrap()
            .trim(),
        "resilience"
    );
}
