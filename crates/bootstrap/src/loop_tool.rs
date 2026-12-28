// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that find, write and run reviewed
// workflows on request, for its clients. If your team needs expertise in
// agent workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! The `loop` tool (SL-SPEC-011 LOP-1 to LOP-6): the conversation agent
//! finds a loop by what it is for, reads what it needs, writes one of its
//! own, and runs one through the harness engine. A run never has more
//! effects than the session that starts it (LOP-3): a session that cannot
//! write runs it read-only.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_workspace::{LoopInfo, LoopSource};
use tokio::sync::Mutex;

use crate::config::Config;

/// What a [`LoopRunner`] is asked to run.
pub struct LoopRun {
    /// The package as a serialized harness bundle (YAML).
    pub bundle_yaml: String,
    /// The run's inputs, a JSON object.
    pub inputs: Value,
    /// The session's configuration.
    pub config: Arc<Config>,
    /// The session's model.
    pub model: Arc<dyn sven_model::ModelProvider>,
    /// The directory the run works in.
    pub root: Option<PathBuf>,
    /// The session cannot write: the run gets read-only tools.
    pub read_only: bool,
}

/// What became of a run: how it ended, its verdict and its execution trail.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct LoopRunReport {
    /// The run continues as the conversation's own loop, where the person
    /// sees its steps and steers it; its end arrives as the loop's end, so
    /// the rest of the report is empty (a connected host, LOP-2).
    pub in_conversation: bool,
    pub conclusion: String,
    pub result: Value,
    pub steps: u64,
    /// One line per record of the run's trace, in order.
    pub trail: Vec<String>,
}

/// Runs a loop through the harness engine; the host that has one provides
/// it (the SDK's engine).
#[async_trait]
pub trait LoopRunner: Send + Sync + std::fmt::Debug {
    /// Runs `request` to its end.
    ///
    /// # Errors
    ///
    /// The reason the run could not start.
    async fn run(&self, request: LoopRun) -> anyhow::Result<LoopRunReport>;

    /// The desk that answers the model's `report` and `fill` calls when a
    /// loop of this conversation drives it (SL-SPEC-014 VRD-1, FIL-1). A
    /// runner that has no conversation loop has none.
    fn desk(&self) -> Option<Arc<sven_harness_runtime::LoopDesk>> {
        None
    }
}

/// The longest harness document the agent may define.
const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

/// What a session gets once its tools are known: only the skills it can
/// run (SL-SPEC-011 G-10), and a `loop` tool when it has a runner and its
/// configuration allows one. A run never has more effects than this
/// session (LOP-3): a session that cannot write runs loops read-only; a
/// hosted session's tool list has no `loop`.
pub fn finish_session(
    registry: &mut sven_tool_registry::ToolRegistry,
    skills: &sven_workspace::SharedSkills,
    runner: Option<&Arc<dyn LoopRunner>>,
    (config, model, root): (
        &Arc<Config>,
        &Arc<dyn sven_model::ModelProvider>,
        Option<&std::path::Path>,
    ),
    mode: Option<sven_vocab::AgentMode>,
) {
    crate::catalog::retain_runnable_skills(skills, registry);
    let allowed = config
        .tools
        .only
        .as_ref()
        .is_none_or(|only| only.iter().any(|t| t == "loop"))
        && !config.tools.disabled.iter().any(|t| t == "loop");
    if let Some(runner) = runner.filter(|_| allowed) {
        let read_only = matches!(
            mode,
            Some(sven_vocab::AgentMode::Research | sven_vocab::AgentMode::Plan)
        );
        registry.register(
            LoopTool::new(
                Arc::clone(runner),
                Arc::clone(config),
                Arc::clone(model),
                root.map(std::path::Path::to_path_buf),
                read_only,
            )
            .with_desk(runner.desk()),
        );
    }
}

/// The `loop` tool.
pub struct LoopTool {
    runner: Arc<dyn LoopRunner>,
    config: Arc<Config>,
    model: Arc<dyn sven_model::ModelProvider>,
    root: Option<PathBuf>,
    read_only: bool,
    /// Loops the agent defined in this session.
    defined: Mutex<Vec<LoopInfo>>,
    /// Answers the calls of a loop that drives this conversation.
    desk: Option<Arc<sven_harness_runtime::LoopDesk>>,
}

impl LoopTool {
    #[must_use]
    pub fn new(
        runner: Arc<dyn LoopRunner>,
        config: Arc<Config>,
        model: Arc<dyn sven_model::ModelProvider>,
        root: Option<PathBuf>,
        read_only: bool,
    ) -> Self {
        Self {
            runner,
            config,
            model,
            root,
            read_only,
            defined: Mutex::new(Vec::new()),
            desk: None,
        }
    }

    /// The tool answers `report` and `fill` calls at `desk`.
    #[must_use]
    pub fn with_desk(mut self, desk: Option<Arc<sven_harness_runtime::LoopDesk>>) -> Self {
        self.desk = desk;
        self
    }

    /// A call of the loop that drives this conversation: the model's report
    /// on the step, or a value for a field.
    fn desk_call(&self, call: &ToolCall, action: &str) -> ToolOutput {
        let Some(desk) = &self.desk else {
            return ToolOutput::err(&call.id, "no loop drives this conversation");
        };
        let answer = match action {
            "report" => desk.report(&call.args),
            _ => desk.fill(&call.args),
        };
        match answer {
            Ok(text) => ToolOutput::ok(&call.id, text),
            Err(why) => ToolOutput::err(&call.id, why),
        }
    }

    async fn loops(&self) -> Vec<LoopInfo> {
        let mut loops = crate::catalog::discover(self.root.as_deref(), false).loops;
        loops.extend(self.defined.lock().await.iter().cloned());
        loops
    }

    async fn find(&self, name: &str) -> Result<LoopInfo, String> {
        let loops = self.loops().await;
        let candidates: Vec<_> = loops.iter().map(sven_workspace::loop_candidate).collect();
        let generation = sven_catalog::resolve(candidates, &sven_catalog::Facts::default(), 0);
        let entry = sven_catalog::search(&generation, sven_catalog::Kind::Loop, name)
            .first()
            .map(|e| (e.path.clone(), e.origin))
            .ok_or_else(|| format!("no loop here matches \"{name}\"; search for one first"))?;
        loops
            .into_iter()
            .rev()
            .find(|l| l.name == entry.0 && l.origin.catalog() == entry.1)
            .ok_or_else(|| format!("no loop here matches \"{name}\""))
    }

    async fn search(&self, call: &ToolCall) -> ToolOutput {
        let query = call.args.get("query").and_then(Value::as_str).unwrap_or("");
        let loops = self.loops().await;
        let candidates: Vec<_> = loops.iter().map(sven_workspace::loop_candidate).collect();
        let generation = sven_catalog::resolve(candidates, &sven_catalog::Facts::default(), 0);
        let found: Vec<_> = if query.trim().is_empty() {
            generation.of_kind(sven_catalog::Kind::Loop).collect()
        } else {
            sven_catalog::search(&generation, sven_catalog::Kind::Loop, query)
        };
        if found.is_empty() {
            return ToolOutput::ok(
                &call.id,
                "No loop matches. You can define one with action=define.",
            );
        }
        let lines: Vec<String> = found
            .iter()
            .map(|e| format!("- {} [{}]: {}", e.path, e.origin.as_str(), e.description))
            .collect();
        ToolOutput::ok(&call.id, lines.join("\n"))
    }

    async fn inspect(&self, call: &ToolCall) -> ToolOutput {
        let Some(name) = call.args.get("name").and_then(Value::as_str) else {
            return ToolOutput::err(&call.id, "action=inspect needs 'name'");
        };
        let found = match self.find(name).await {
            Ok(found) => found,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let bundle = match bundle_of(&found) {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        match bundle.compile() {
            Ok(compiled) => {
                let plan = &compiled.plan;
                let report = json!({
                    "name": found.name,
                    "origin": found.origin.as_str(),
                    "description": found.description,
                    "inputs": plan.inputs,
                    "outputs": plan.outputs,
                    "capabilities": plan.capabilities,
                    "limits": plan.limits,
                    "tasks": task_names(&bundle.document),
                    "digest": compiled.digest,
                });
                ToolOutput::ok(&call.id, report.to_string())
            }
            Err(e) => ToolOutput::err(&call.id, format!("the loop does not compile: {e}")),
        }
    }

    async fn define(&self, call: &ToolCall) -> ToolOutput {
        let (Some(name), Some(document)) = (
            call.args.get("name").and_then(Value::as_str),
            call.args.get("document").and_then(Value::as_str),
        ) else {
            return ToolOutput::err(&call.id, "action=define needs 'name' and 'document'");
        };
        let name = name.trim().to_lowercase();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return ToolOutput::err(
                &call.id,
                "a loop name has letters, digits, '-' and '_' only",
            );
        }
        if document.len() > MAX_DOCUMENT_BYTES {
            return ToolOutput::err(&call.id, "the document is larger than 256 KiB");
        }
        let bundle = sven_harness_spec::HarnessBundle {
            document: document.to_string(),
            ..Default::default()
        };
        // A loop the agent writes is checked like any other (LOP-3).
        let compiled = match bundle.compile() {
            Ok(c) => c,
            Err(e) => {
                return ToolOutput::err(&call.id, format!("the loop does not compile: {e}"));
            }
        };
        let info = match sven_workspace::session_loop(&name, document) {
            Ok(info) => info,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let mut defined = self.defined.lock().await;
        defined.retain(|l| l.name != name);
        defined.push(info);
        ToolOutput::ok(
            &call.id,
            format!(
                "Defined loop {name} (revision {}). Run it with action=run.",
                &compiled.digest[..12]
            ),
        )
    }

    async fn run(&self, call: &ToolCall) -> ToolOutput {
        let Some(name) = call.args.get("name").and_then(Value::as_str) else {
            return ToolOutput::err(&call.id, "action=run needs 'name'");
        };
        let found = match self.find(name).await {
            Ok(found) => found,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let bundle = match bundle_of(&found) {
            Ok(b) => b,
            Err(e) => return ToolOutput::err(&call.id, e),
        };
        let bundle_yaml = match serde_yaml::to_string(&bundle) {
            Ok(y) => y,
            Err(e) => return ToolOutput::err(&call.id, format!("the loop cannot be read: {e}")),
        };
        let inputs = call
            .args
            .get("inputs")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let request = LoopRun {
            bundle_yaml,
            inputs,
            config: Arc::clone(&self.config),
            model: Arc::clone(&self.model),
            root: self.root.clone(),
            read_only: self.read_only,
        };
        match self.runner.run(request).await {
            Ok(report) if report.in_conversation => ToolOutput::ok(
                &call.id,
                format!(
                    "Loop {} started as this conversation's loop: the person sees its steps and can steer, pause or \
                     cancel it. Its result arrives when the loop ends; do not start it again.",
                    found.name
                ),
            ),
            Ok(report) => {
                let text = format!(
                    "Loop {} ended: {} after {} steps.\nResult: {}\nTrail:\n{}",
                    found.name,
                    report.conclusion,
                    report.steps,
                    report.result,
                    report.trail.join("\n")
                );
                ToolOutput::ok(&call.id, text)
            }
            Err(e) => ToolOutput::err(&call.id, format!("the loop did not start: {e:#}")),
        }
    }
}

/// The names of a document's workflow tasks, read without compiling.
fn task_names(document: &str) -> Vec<String> {
    serde_yaml::from_str::<serde_yaml::Value>(document)
        .ok()
        .and_then(|v| v.get("workflow").and_then(|w| w.as_sequence()).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .collect()
}

/// The harness bundle of `found`.
fn bundle_of(found: &LoopInfo) -> Result<sven_harness_spec::HarnessBundle, String> {
    match &found.source {
        LoopSource::Dir(dir) => {
            sven_harness_spec::package::load_package(dir).map_err(|e| e.to_string())
        }
        LoopSource::Document(text) => Ok(sven_harness_spec::HarnessBundle {
            document: text.clone(),
            ..Default::default()
        }),
        LoopSource::Held(files) => {
            // A built-in package is laid out once in a private directory
            // and read as any package is.
            let dir = std::env::temp_dir().join(format!(
                "sven-loop-{}-{}",
                found.name,
                std::process::id()
            ));
            for (rel, bytes) in files {
                let path = dir.join(rel);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            }
            let bundle = sven_harness_spec::package::load_package(&dir).map_err(|e| e.to_string());
            let _ = std::fs::remove_dir_all(&dir);
            bundle
        }
    }
}

#[async_trait]
impl Tool for LoopTool {
    fn name(&self) -> &str {
        "loop"
    }

    fn summary(&self) -> &str {
        "Find, inspect, define and run loops: reviewed multi-step workflows."
    }

    fn description(&self) -> &str {
        "Loops are multi-step workflows with checks, run by the harness engine.\n\
         action=search finds loops by what they are for ('query'); action=inspect shows a\n\
         loop's inputs, tasks and limits ('name'); action=define writes a loop for this\n\
         session from a harness document ('name', 'document'), refused unless it compiles;\n\
         action=run runs one ('name', 'inputs' as a JSON object, for example the\n\
         repository to work on) and returns how it ended and its trail of steps. A run\n\
         never has more effects than this session.\n\
         When a loop drives this conversation: action=report says that the step you were\n\
         prompted for is done ('status' done, with 'evidence') or blocked ('status' blocked,\n\
         with 'obstacle': what a person must do); action=fill gives a field its value\n\
         ('name', 'value', and 'found_at': where you found it)."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["search", "inspect", "define", "run", "report", "fill"] },
                "query": { "type": "string", "description": "[search] What the loop is for" },
                "name": { "type": "string", "description": "[inspect, define, run] The loop" },
                "document": { "type": "string", "description": "[define] The harness document (YAML)" },
                "inputs": { "type": "object", "description": "[run] The loop's inputs" },
                "status": { "type": "string", "enum": ["done", "blocked"], "description": "[report] Whether the step is done or blocked" },
                "evidence": { "type": "string", "description": "[report] What shows that the step is done" },
                "obstacle": { "type": "string", "description": "[report] What a person must do, when blocked" },
                "needs": { "type": "array", "items": { "type": "string" }, "description": "[report] Fields you could not find a value for" },
                "value": { "description": "[fill] The field's value" },
                "found_at": { "type": "string", "description": "[fill] Where you found the value" }
            },
            "required": ["action"],
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        // Gated like the task tool: a state that may not start children
        // may not start a loop either.
        ToolCapability::SpawnChild
    }

    /// `report` and `fill` start nothing and change no file: they say what
    /// the model found and sven validates it, so a state that may not start
    /// children still lets a loop's step be reported on.
    fn call_capability(&self, args: &Value) -> ToolCapability {
        match args.get("action").and_then(Value::as_str) {
            Some("report" | "fill") => ToolCapability::ReadFile,
            _ => self.kernel_capability(),
        }
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        match call.args.get("action").and_then(Value::as_str) {
            Some("search") => self.search(call).await,
            Some("inspect") => self.inspect(call).await,
            Some("define") => self.define(call).await,
            Some("run") => self.run(call).await,
            Some(action @ ("report" | "fill")) => self.desk_call(call, action),
            Some(other) => ToolOutput::err(
                &call.id,
                format!(
                    "unknown action '{other}'. Valid: search, inspect, define, run, report, fill"
                ),
            ),
            None => ToolOutput::err(&call.id, "missing required parameter 'action'"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct Recorder(AtomicUsize, std::sync::Mutex<Option<(String, Value, bool)>>);

    #[async_trait]
    impl LoopRunner for Recorder {
        async fn run(&self, request: LoopRun) -> anyhow::Result<LoopRunReport> {
            self.0.fetch_add(1, Ordering::SeqCst);
            *self.1.lock().unwrap() =
                Some((request.bundle_yaml, request.inputs, request.read_only));
            Ok(LoopRunReport {
                conclusion: "success".into(),
                result: json!({"verdict": "ok"}),
                steps: 2,
                trail: vec!["step look: done".into()],
                ..LoopRunReport::default()
            })
        }
    }

    fn call(args: Value) -> ToolCall {
        ToolCall {
            id: "c".into(),
            name: "loop".into(),
            args,
        }
    }

    const DOC: &str = "api_version: \"2\"\nname: check\ndescription: Check a repository\nexecution: { limits: { model_turns: 2 } }\ninputs: { repo: string }\nworkflow:\n  - name: look\n    task: \"Look at {{ inputs.repo }}.\"\n";

    #[tokio::test]
    async fn a_loop_is_found_by_its_purpose_inspected_defined_and_run_bounded_by_the_session() {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path().join(".agents/loops/cra-research");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("harness.yaml"),
            DOC.replace("name: check", "name: cra-research").replace(
                "Check a repository",
                "Research the CRA duties of a repository",
            ),
        )
        .unwrap();
        let runner = Arc::new(Recorder(AtomicUsize::new(0), std::sync::Mutex::new(None)));
        let tool = LoopTool::new(
            runner.clone(),
            Arc::new(Config::default()),
            Arc::new(sven_model_mock::ScriptedMockProvider::new(vec![])),
            Some(project.path().to_path_buf()),
            true,
        );
        let found = tool
            .execute(&call(json!({"action": "search", "query": "CRA research"})))
            .await;
        assert!(found.content.contains("cra-research"), "{}", found.content);

        let inspected = tool
            .execute(&call(json!({"action": "inspect", "name": "cra-research"})))
            .await;
        assert!(!inspected.is_error, "{}", inspected.content);
        assert!(
            inspected.content.contains("\"tasks\":[\"look\"]"),
            "{}",
            inspected.content
        );

        let ran = tool
            .execute(&call(
                json!({"action": "run", "name": "cra research", "inputs": {"repo": "x"}}),
            ))
            .await;
        assert!(
            ran.content.contains("success after 2 steps"),
            "{}",
            ran.content
        );
        let (bundle, inputs, read_only) = runner.1.lock().unwrap().clone().unwrap();
        assert!(bundle.contains("cra-research"));
        assert_eq!(inputs, json!({"repo": "x"}));
        assert!(read_only, "a read-only session runs loops read-only");

        let bad = tool
            .execute(&call(
                json!({"action": "define", "name": "mine", "document": "nonsense: ["}),
            ))
            .await;
        assert!(bad.is_error);
        let good = tool
            .execute(&call(
                json!({"action": "define", "name": "mine", "document": DOC}),
            ))
            .await;
        assert!(!good.is_error, "{}", good.content);
        let ran = tool
            .execute(&call(json!({"action": "run", "name": "mine"})))
            .await;
        assert!(!ran.is_error);
        assert_eq!(runner.0.load(Ordering::SeqCst), 2);
    }
}
