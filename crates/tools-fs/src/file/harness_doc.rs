// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `harness_edit` and `harness_read`: change a harness document in the
//! workspace by key path, and read it or one part of it.
//!
//! One `harness_edit` call carries every operation of a change (set, remove,
//! insert, move, rename) and is validated by the harness compiler as a whole:
//! the file is written only when the result compiles, and a refusal names
//! every error with its path, so a model fixes a mistake in one more call
//! instead of rewriting the document. The operations themselves are
//! `sven_harness_spec::edit`; these tools only read and write the file.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in letting agents change their
//! own workflows safely then you can procure our services by sending an
//! email to info@swedishembedded.com.

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_harness_spec::edit::{apply_edits, read_part, revision_digest, EditOp, EditRefusal};
use sven_harness_spec::package::load_revision;
use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolDisplay, ToolOutput};
use sven_tool_api::{OpenMode, PathScope};
use sven_vocab::AgentMode;

/// The JSON Schema of one edit operation, as the model is shown it.
fn op_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "op": {"enum": ["set", "remove", "insert", "move", "rename"]},
            "path": {"type": "string"},
            "value": {},
            "task": {"description": "insert: the task object; move, rename: its name"},
            "before": {"type": "string"},
            "after": {"type": "string"},
            "into": {"type": "string", "description": "a loop task, to append to its do:"},
            "to": {"type": "string"}
        },
        "required": ["op"],
        "additionalProperties": false
    })
}

/// The harness document at `path`, with what it imports.
fn load(
    scope: &PathScope,
    call: &ToolCall,
    path: &str,
) -> Result<sven_harness_spec::HarnessBundle, ToolOutput> {
    let resolved = scope.resolve_for(call, path)?;
    let bundle = load_revision(&resolved).map_err(|e| ToolOutput::err(&call.id, e.to_string()))?;
    let is_bundle_file = serde_yaml::from_str::<serde_yaml::Value>(&bundle.document)
        .ok()
        .is_some_and(|v| v.get("document").is_some());
    if is_bundle_file {
        return Err(ToolOutput::err(
            &call.id,
            format!("{path} is a bundle file; edit the documents of its package instead"),
        ));
    }
    Ok(bundle)
}

fn text_arg<'a>(call: &'a ToolCall, name: &str) -> Option<&'a str> {
    call.args.get(name).and_then(Value::as_str)
}

/// Changes a harness document in the workspace by key-path operations.
#[derive(Clone, Debug, Default)]
pub struct HarnessEditTool {
    scope: PathScope,
}

impl HarnessEditTool {
    /// Resolves its paths through `scope`.
    #[must_use]
    pub fn new(scope: PathScope) -> Self {
        Self { scope }
    }
}

#[async_trait]
impl Tool for HarnessEditTool {
    fn name(&self) -> &str {
        "harness_edit"
    }

    fn summary(&self) -> &str {
        "Change a harness workflow file by key paths in one validated call."
    }

    fn description(&self) -> &str {
        "Apply operations, in order, to a harness workflow file; it is written only if the\n\
         result compiles, else every error comes back with its op index and path. Put the\n\
         whole change in one call. Paths: `tasks.<name>.<key>...` (a task by name, also in a\n\
         loop's do:) or a top-level key path (`gates.test.timeout`).\n\
         {op:set,path,value} {op:remove,path} {op:insert,task:{name,..},before|after|into}\n\
         {op:move,task,before|after|into} {op:rename,task,to} (references follow)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "ops": {"type": "array", "items": op_schema(), "minItems": 1},
                "base_digest": {"type": "string", "description": "Refuse if the file is no longer this revision"}
            },
            "required": ["path", "ops"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Ask
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::WriteFile
    }

    fn modes(&self) -> &[AgentMode] {
        &[AgentMode::Agent]
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let Some(path) = text_arg(call, "path") else {
            return ToolOutput::err(&call.id, "`path` is required: the harness document file");
        };
        let ops: Vec<EditOp> = match call.args.get("ops").cloned().map(serde_json::from_value) {
            Some(Ok(ops)) => ops,
            Some(Err(e)) => {
                return ToolOutput::err(&call.id, format!("`ops` is not a list of operations: {e}"))
            }
            None => return ToolOutput::err(&call.id, "`ops` is required: a list of operations"),
        };
        let bundle = match load(&self.scope, call, path) {
            Ok(bundle) => bundle,
            Err(refused) => return refused,
        };
        let edited = match apply_edits(&bundle, &ops, text_arg(call, "base_digest")) {
            Ok(edited) => edited,
            Err(refusal) => {
                let mut answer = serde_json::to_value(&refusal).unwrap_or_default();
                answer["written"] = json!(false);
                if let EditRefusal::Invalid { .. } = refusal {
                    answer["hint"] = json!("fix the listed ops and send them all again");
                }
                return ToolOutput::err(&call.id, answer.to_string());
            }
        };
        let file = match self.scope.open(path, OpenMode::Truncate) {
            Ok(file) => file,
            Err(e) => return e.into_output(call, "write error"),
        };
        if let Err(e) = std::io::Write::write_all(&mut &file, edited.document.as_bytes()) {
            return ToolOutput::err(&call.id, format!("write error: {e}"));
        }
        let answer = json!({
            "written": true,
            "applied": ops.len(),
            "summary": edited.text,
            "changes": edited.summary,
            "revision_digest": edited.revision_digest,
            "plan_digest": edited.plan_digest,
        });
        ToolOutput::ok(&call.id, answer.to_string())
    }
}

impl ToolDisplay for HarnessEditTool {
    fn display_name(&self) -> &str {
        "HarnessEdit"
    }
    fn icon(&self) -> &str {
        "🧩"
    }
    fn category(&self) -> &str {
        "file"
    }
    fn collapsed_summary(&self, args: &Value) -> String {
        let count = args
            .get("ops")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        format!(
            "{} ({count} ops)",
            args.get("path").and_then(Value::as_str).unwrap_or("")
        )
    }
}

/// Reads a harness document in the workspace, whole or one part by path.
#[derive(Clone, Debug, Default)]
pub struct HarnessReadTool {
    scope: PathScope,
}

impl HarnessReadTool {
    /// Resolves its paths through `scope`.
    #[must_use]
    pub fn new(scope: PathScope) -> Self {
        Self { scope }
    }
}

#[async_trait]
impl Tool for HarnessReadTool {
    fn name(&self) -> &str {
        "harness_read"
    }

    fn summary(&self) -> &str {
        "Read a harness workflow file, or one part by key path, with its revision digest."
    }

    fn description(&self) -> &str {
        "Read a harness workflow file, or the part at a key path (`tasks.implement.verify`),\n\
         as YAML after its revision digest. `journal` (a conversation's journal dir) adds\n\
         each task's state in the last run, or in `run`."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "key": {"type": "string", "description": "Omit for the whole document"},
                "journal": {"type": "string"},
                "run": {"type": "string"}
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        let Some(path) = text_arg(call, "path") else {
            return ToolOutput::err(&call.id, "`path` is required: the harness document file");
        };
        let bundle = match load(&self.scope, call, path) {
            Ok(bundle) => bundle,
            Err(refused) => return refused,
        };
        let part = match read_part(&bundle.document, text_arg(call, "key")) {
            Ok(part) => serde_yaml::to_string(&part).unwrap_or_default(),
            Err(error) => return ToolOutput::err(&call.id, json!(error).to_string()),
        };
        let mut text = format!("revision_digest: {}\n---\n{part}", revision_digest(&bundle));
        if let Some(journal) = text_arg(call, "journal") {
            let dir = match self.scope.resolve_for(call, journal) {
                Ok(dir) => dir,
                Err(refused) => return refused,
            };
            match run_state(&bundle, &dir, text_arg(call, "run")) {
                Ok(state) => text.push_str(&format!("---\n{state}")),
                Err(why) => return ToolOutput::err(&call.id, why),
            }
        }
        ToolOutput::ok(&call.id, text)
    }
}

/// Where each task of a run stands, as YAML: the run's id, how it ended (once
/// it has) and each task's state, from the journal in `dir` alone. A task's
/// state is that of its compiled step the journal changed last; steps of the
/// workflow's own success checks are filed under `$success`.
fn run_state(
    bundle: &sven_harness_spec::HarnessBundle,
    dir: &std::path::Path,
    run: Option<&str>,
) -> Result<String, String> {
    let (Some(root), Some(conversation)) = (dir.parent(), dir.file_name().and_then(|n| n.to_str()))
    else {
        return Err(format!(
            "{} is not a conversation's journal directory",
            dir.display()
        ));
    };
    let entries = sven_journal::read(root, conversation)
        .map_err(|e| format!("the journal cannot be read: {e}"))?;
    let Some(steps) = sven_journal::run_steps(&entries, run) else {
        return Err(match run {
            Some(run) => format!("the journal holds no run `{run}`"),
            None => "the journal holds no run".to_string(),
        });
    };
    let plan = bundle
        .compile()
        .map_err(|e| format!("the document does not compile: {e}"))?
        .plan;
    let mut tasks: std::collections::BTreeMap<String, sven_journal::StepStatus> =
        std::collections::BTreeMap::new();
    for (step, status) in &steps.steps {
        let task = plan
            .source_map
            .get(step)
            .and_then(|origin| origin.task.clone())
            .unwrap_or_else(|| "$success".to_string());
        let newer = tasks.get(&task).is_none_or(|known| known.seq < status.seq);
        if newer {
            tasks.insert(task, *status);
        }
    }
    let view = json!({
        "run": steps.run,
        "ended": steps.ended,
        "tasks": tasks
            .into_iter()
            .map(|(task, status)| (task, json!(status.state)))
            .collect::<serde_json::Map<String, Value>>(),
    });
    Ok(serde_yaml::to_string(&view).unwrap_or_default())
}

impl ToolDisplay for HarnessReadTool {
    fn display_name(&self) -> &str {
        "HarnessRead"
    }
    fn icon(&self) -> &str {
        "🧩"
    }
    fn category(&self) -> &str {
        "file"
    }
    fn collapsed_summary(&self, args: &Value) -> String {
        let path = args.get("path").and_then(Value::as_str).unwrap_or("");
        match args.get("key").and_then(Value::as_str) {
            Some(key) => format!("{path} {key}"),
            None => path.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "api_version: \"2\"\nname: t\nexecution:\n  limits: { model_turns: 4 }\n\
                       workflow:\n  - name: plan\n    task: Plan.\n";

    fn call(name: &str, args: Value) -> ToolCall {
        ToolCall {
            id: "c1".into(),
            name: name.into(),
            args,
        }
    }

    #[tokio::test]
    async fn an_edit_is_written_only_when_it_compiles_and_reads_back_by_path() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("harness.yaml"), DOC).unwrap();
        let scope = PathScope::confined(dir.path()).unwrap();
        let edit = HarnessEditTool::new(scope.clone());
        let read = HarnessReadTool::new(scope);

        let refused = edit
            .execute(&call(
                "harness_edit",
                json!({"path": "harness.yaml", "ops": [
                    {"op": "set", "path": "tasks.plan.verify", "value": ["nosuch"]},
                    {"op": "remove", "path": "tasks.ghost"}
                ]}),
            ))
            .await;
        assert!(refused.is_error);
        assert!(
            refused.content.contains("tasks.ghost"),
            "{}",
            refused.content
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("harness.yaml")).unwrap(),
            DOC
        );

        let done = edit
            .execute(&call(
                "harness_edit",
                json!({"path": "harness.yaml", "ops": [
                    {"op": "insert", "task": {"name": "build", "task": "Build."}, "after": "plan"}
                ]}),
            ))
            .await;
        assert!(!done.is_error, "{}", done.content);
        let answer: Value = serde_json::from_str(&done.content).unwrap();
        assert_eq!(answer["changes"]["added"], json!(["build"]));

        let part = read
            .execute(&call(
                "harness_read",
                json!({"path": "harness.yaml", "key": "tasks.build.task"}),
            ))
            .await;
        assert!(!part.is_error, "{}", part.content);
        let digest = answer["revision_digest"].as_str().unwrap();
        assert!(part
            .content
            .starts_with(&format!("revision_digest: {digest}")));
        assert!(part.content.ends_with("Build.\n"), "{}", part.content);
    }

    #[tokio::test]
    async fn given_a_journal_it_shows_where_each_task_of_the_run_stands() {
        use sven_journal::{AttemptOutcome, Body, Journal, Writer};
        let dir = tempfile::tempdir().unwrap();
        let doc = format!("{DOC}  - name: build\n    task: Build.\n");
        std::fs::write(dir.path().join("harness.yaml"), &doc).unwrap();
        let journal = Journal::open(&dir.path().join("journals"), "c1", Writer::host("h")).unwrap();
        let step = |step: &str| Body::StepStarted {
            run: "r1".into(),
            step: step.into(),
            primitive: "agent".into(),
            item: None,
            attempt: None,
            environment: None,
            repositories: Vec::new(),
            artifacts_used: Vec::new(),
        };
        for body in [
            Body::RunStarted {
                run: "r1".into(),
                plan_digest: "p".into(),
                bundle_digest: None,
                input_digest: "i".into(),
            },
            step("plan__work"),
            Body::AttemptEnded {
                run: "r1".into(),
                step: "plan__work".into(),
                outcome: AttemptOutcome::Completed,
                item: None,
                call_id: None,
                duration_ms: None,
                reason: None,
                repositories: Vec::new(),
                artifacts_used: Vec::new(),
            },
            step("build__work"),
        ] {
            journal.record(body).unwrap();
        }
        let scope = PathScope::confined(dir.path()).unwrap();
        let read = HarnessReadTool::new(scope);
        let shown = read
            .execute(&call(
                "harness_read",
                json!({"path": "harness.yaml", "journal": "journals/c1"}),
            ))
            .await;
        assert!(!shown.is_error, "{}", shown.content);
        let state = shown.content.rsplit("---\n").next().unwrap();
        let state: Value = serde_yaml::from_str(state).unwrap();
        assert_eq!(state["run"], "r1");
        assert_eq!(
            state["tasks"],
            json!({"plan": "completed", "build": "running"})
        );

        let missing = read
            .execute(&call(
                "harness_read",
                json!({"path": "harness.yaml", "journal": "journals/c1", "run": "r9"}),
            ))
            .await;
        assert!(missing.is_error && missing.content.contains("r9"));
    }
}
