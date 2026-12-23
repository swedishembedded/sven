// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for measuring what a model can do
// as it is trained, for its clients. If your team needs expertise in
// capability evaluation of agent models then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec: a fixed panel of tasks is evaluated the same way against successive
//! models.
//!
//! An embedding application evaluates each checkpoint of a model it trains on
//! the same tasks. Every task verifies its own outcome (a gate runs a command,
//! the model's claim decides nothing), a failed task is reported as failed and
//! a task that could not run as an error, never dropped, and each report names
//! the panel it evaluated and, through its trajectories, the model that
//! answered.

use std::sync::Arc;

use serde_json::{json, Value};
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::evaluation::{Panel, PanelTask, TaskVerdict};
use sven_sdk::tool::{
    ApprovalPolicy as ToolApprovalPolicy, Tool, ToolCall, ToolCapability, ToolOutput,
};
use sven_sdk::{Engine, RunOptions};

/// The command a gate runs: `pass` exits 0, anything else 1.
struct Gate;

#[async_trait::async_trait]
impl Tool for Gate {
    fn name(&self) -> &str {
        "shell_gate"
    }
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ExecuteShell
    }
    fn description(&self) -> &str {
        "runs a gate's command"
    }
    fn parameters_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }
    fn default_policy(&self) -> ToolApprovalPolicy {
        ToolApprovalPolicy::Auto
    }
    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let passes = call.args.to_string().contains("\"pass\"");
        ToolOutput::ok(
            &call.id,
            json!({ "exit_code": i64::from(!passes), "timed_out": false, "error": null,
                    "stdout": "", "stderr": "" })
            .to_string(),
        )
    }
}

/// A task that asks the model for a word, then runs `check` as its gate.
fn task(id: &str, check: &str) -> PanelTask {
    PanelTask {
        id: id.into(),
        document: format!(
            r#"
api_version: "2"
name: {id}
execution: {{ limits: {{ model_turns: 4 }} }}
gates:
  check: {{ command: [{check}] }}
workflow:
  - name: answer
    model_only: true
    task: "Say a word."
  - name: verify
    verify: [check]
outputs:
  word: {{ type: string, value: "{{{{ tasks.answer.output }}}}" }}
"#
        ),
        inputs: json!({}),
    }
}

/// An engine whose model, standing for one checkpoint, answers every task.
fn checkpoint(model: &str, tasks: usize) -> Engine {
    let script = |_| {
        vec![
            ResponseEvent::Served {
                model: model.into(),
                seed: None,
            },
            ResponseEvent::TextDelta("word".into()),
            ResponseEvent::Done,
        ]
    };
    Engine::builder()
        .model_provider(
            Arc::new(ScriptedMockProvider::new((0..tasks).map(script).collect())) as Arc<_>,
        )
        .tool(Arc::new(Gate))
        .build()
        .expect("an engine builds")
}

fn panel() -> Panel {
    Panel::new(vec![
        task("passes", "pass"),
        task("fails", "fail"),
        // Its harness needs a topic the panel does not give.
        PanelTask {
            document: task("refused", "pass")
                .document
                .replace("workflow:", "inputs:\n  topic: string\nworkflow:"),
            ..task("refused", "pass")
        },
    ])
    .expect("a valid panel")
}

#[tokio::test]
async fn each_checkpoint_is_evaluated_on_the_same_verified_tasks() {
    let panel = panel();
    for model in ["ckpt-100", "ckpt-200"] {
        let engine = checkpoint(model, 4);
        let report = engine.evaluate(&panel, RunOptions::new).await;
        assert_eq!(report.panel, panel.digest());
        let ids: Vec<&str> = report.tasks.iter().map(|t| t.task.as_str()).collect();
        assert_eq!(ids, ["passes", "fails", "refused"], "every task, in order");
        assert_eq!(report.passed(), 1);
        assert_eq!(
            report.tasks[0].verdict,
            TaskVerdict::Passed(json!({"word": "word"}))
        );
        assert!(
            matches!(&report.tasks[1].verdict, TaskVerdict::Failed { code, .. } if code == "gate_failed"),
            "the gate's refusal is the verdict, not the model's answer: {:?}",
            report.tasks[1].verdict
        );
        assert!(
            matches!(report.tasks[2].verdict, TaskVerdict::Error(_)),
            "a task that could not start is an error: {:?}",
            report.tasks[2].verdict
        );
        // The same engine evaluates the panel again, to the same verdicts.
        let again = engine.evaluate(&panel, RunOptions::new).await;
        let verdicts = |r: &sven_sdk::evaluation::PanelReport| {
            r.tasks
                .iter()
                .map(|t| t.verdict.passed())
                .collect::<Vec<_>>()
        };
        assert_eq!(verdicts(&again), verdicts(&report));
        // Each run's requests name the checkpoint that answered them.
        for evaluation in &report.tasks[..2] {
            let trajectory = evaluation.trajectory.as_ref().expect("a run's trajectory");
            let text = serde_json::to_string(trajectory).expect("serializes");
            assert!(
                text.contains(&format!("\"model_name\":\"{model}\"")),
                "{}: {text}",
                evaluation.task
            );
        }
    }
}

#[test]
fn a_panel_is_checked_before_any_model_is_asked() {
    assert!(Panel::new(Vec::new()).is_err(), "an empty panel");
    assert!(
        Panel::new(vec![task("a", "pass"), task("a", "pass")]).is_err(),
        "two tasks with one id"
    );
    let broken = PanelTask {
        document: "not: a harness".into(),
        ..task("b", "pass")
    };
    assert!(
        Panel::new(vec![broken]).is_err(),
        "a document that does not compile"
    );
    let other = Panel::new(vec![task("passes", "pass")]).expect("valid");
    assert_ne!(other.digest(), panel().digest(), "a different panel");
}
