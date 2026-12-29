// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that find, write and run reviewed
// workflows on request, for its clients. If your team needs expertise in
// agent workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! The `loop` tool (SL-SPEC-014 section 20): one tool with eight actions,
//! `find`, `read`, `write`, `edit`, `fill`, `report`, `control` and `save`.
//! The plan lives in the conversation (the journal's revision entries); the
//! tool reaches it through the [`ConversationLoop`] port, never over the
//! wire (PRO-6), and holds no plan of its own.
//!
//! The rules of 11.3 are applied here, in the call, so a refusal names the
//! argument and what to write instead (CAP-1). The machine refuses what a
//! turn that a loop prompt started may not call at all (AUT-2); this tool
//! refuses the rest of what that turn may not do to a protected step.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_hsm::ToolCapability;
use sven_tool_api::policy::ApprovalPolicy;
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_workspace::{LoopInfo, LoopSource};

use crate::config::Config;

mod goal_guard;
mod library;
mod plan;
mod port;
mod read;
mod schema;

pub use library::{
    check_name, DirectoryLibrary, LibraryEntry, LibraryInput, LoopLibrary, LIBRARY_LIST_MAX,
};
pub use plan::{save_plan, SaveRequest, Saved};
pub use port::{Change, ChangeKind, Control, ConversationLoop, Held, PreFill};

/// A session's `loop` tool, once its tools are known: only the skills it can
/// run (SL-SPEC-011 G-10), and the `loop` tool unless the configuration
/// turns it off or the profile keeps a fixed tool set (`offered` is false:
/// the compact profile). The tool is in every session (TOL-1, AWR-4): a session with
/// no loop host of its own answers a plan call with why.
pub fn finish_session(
    registry: &mut sven_tool_registry::ToolRegistry,
    skills: &sven_workspace::SharedSkills,
    port: Option<&Arc<dyn ConversationLoop>>,
    (config, root): (&Arc<Config>, Option<&std::path::Path>),
    offered: bool,
) {
    crate::catalog::retain_runnable_skills(skills, registry);
    let allowed = config
        .tools
        .only
        .as_ref()
        .is_none_or(|only| only.iter().any(|t| t == "loop"))
        && !config.tools.disabled.iter().any(|t| t == "loop");
    // A thread has one driver (DRV-2).
    for (name, refusal) in [
        (sven_vocab::goal::SET_GOAL_TOOL, goal_guard::REFUSAL),
        (
            sven_vocab::goal::UPDATE_GOAL_TOOL,
            goal_guard::UPDATE_REFUSAL,
        ),
    ] {
        if let (Some(port), Some(goal)) = (port, registry.get(name)) {
            registry.register(goal_guard::GoalGuard {
                inner: goal,
                port: Arc::clone(port),
                refusal,
            });
        }
    }
    if allowed && offered {
        let root = root.map(std::path::Path::to_path_buf);
        let home = sven_roots::home_dir();
        registry.register(
            LoopTool::new(port.cloned(), root.clone())
                .with_library(Arc::new(DirectoryLibrary::new(root, home))),
        );
    }
}

/// The `loop` tool.
pub struct LoopTool {
    port: Option<Arc<dyn ConversationLoop>>,
    library: Option<Arc<dyn LoopLibrary>>,
    root: Option<PathBuf>,
}

impl LoopTool {
    #[must_use]
    pub fn new(port: Option<Arc<dyn ConversationLoop>>, root: Option<PathBuf>) -> Self {
        Self {
            port,
            library: None,
            root,
        }
    }

    /// Where `save` keeps a plan.
    #[must_use]
    pub fn with_library(mut self, library: Arc<dyn LoopLibrary>) -> Self {
        self.library = Some(library);
        self
    }

    fn desk(&self) -> Option<Arc<sven_harness_runtime::LoopDesk>> {
        self.port.as_ref().and_then(|p| p.desk())
    }

    fn port(&self) -> Result<&Arc<dyn ConversationLoop>, String> {
        self.port.as_ref().ok_or_else(|| {
            "this session holds no loop of its own: a loop is made and run in a conversation that a host drives (for example a connected computer)"
                .to_string()
        })
    }

    fn loops(&self) -> Vec<LoopInfo> {
        crate::catalog::discover(self.root.as_deref(), false).loops
    }

    fn lookup(&self, name: &str) -> Result<LoopInfo, String> {
        let loops = self.loops();
        let candidates: Vec<_> = loops.iter().map(sven_workspace::loop_candidate).collect();
        let generation = sven_catalog::resolve(candidates, &sven_catalog::Facts::default(), 0);
        let entry = sven_catalog::search(&generation, sven_catalog::Kind::Loop, name)
            .first()
            .map(|e| (e.path.clone(), e.origin))
            .ok_or_else(|| {
                format!("`name`/`from`: no saved loop or template matches \"{name}\"; call find to see what exists")
            })?;
        loops
            .into_iter()
            .rev()
            .find(|l| l.name == entry.0 && l.origin.catalog() == entry.1)
            .ok_or_else(|| format!("`name`/`from`: no saved loop matches \"{name}\""))
    }

    fn find(&self, args: &Value) -> Result<String, String> {
        let query = text(args, "query").unwrap_or_default();
        let loops = self.loops();
        let candidates: Vec<_> = loops.iter().map(sven_workspace::loop_candidate).collect();
        let generation = sven_catalog::resolve(candidates, &sven_catalog::Facts::default(), 0);
        let found: Vec<_> = if query.trim().is_empty() {
            generation.of_kind(sven_catalog::Kind::Loop).collect()
        } else {
            sven_catalog::search(&generation, sven_catalog::Kind::Loop, &query)
        };
        if found.is_empty() {
            return Ok(
                "No saved loop or template matches. Write a plan with `write` and a `document`."
                    .into(),
            );
        }
        let lines: Vec<String> = found
            .iter()
            .map(|e| format!("- {} [{}]: {}", e.path, e.origin.as_str(), e.description))
            .collect();
        Ok(format!(
            "{}\nUse write with from=<name> to make one the conversation's plan.",
            lines.join("\n")
        ))
    }

    async fn read(&self, args: &Value) -> Result<String, String> {
        if let Some(name) = text(args, "name") {
            return self.inspect(&name);
        }
        let port = self.port()?;
        let Some(held) = port.held().await else {
            return Ok("This conversation has no loop. Make one with `write`.".into());
        };
        if args.get("as_yaml").and_then(Value::as_bool) == Some(true) {
            return port.yaml().await;
        }
        if let Some(step) = text(args, "step") {
            return plan::step_text(&held.bundle, &step);
        }
        match port.pane().await {
            Some(pane) => Ok(read::render(&pane)),
            None => Ok(plan::outline_text(&held)),
        }
    }

    fn inspect(&self, name: &str) -> Result<String, String> {
        let found = self.lookup(name)?;
        let bundle = bundle_of(&found)?;
        let compiled = bundle
            .compile()
            .map_err(|e| format!("the loop does not compile: {e}"))?;
        let plan = &compiled.plan;
        Ok(json!({
            "name": found.name,
            "origin": found.origin.as_str(),
            "description": found.description,
            "inputs": plan.inputs,
            "steps": sven_harness_spec::plan_author::step_names(&bundle),
            "capabilities": plan.capabilities,
            "limits": plan.limits,
            "digest": compiled.digest,
        })
        .to_string())
    }

    async fn call(&self, call: &ToolCall) -> Result<String, String> {
        let (turn, args) = split_origin(&call.args);
        let args = &args;
        match text(args, "action").as_deref() {
            Some("find") => self.find(args),
            Some("read") => self.read(args).await,
            Some("write") => plan::write(self, args, turn).await,
            Some("edit") => plan::edit(self, args, turn).await,
            Some("fill") => plan::fill(self, args).await,
            Some("report") => match self.desk() {
                Some(desk) => desk.report(args),
                None => Err("no loop drives this conversation".into()),
            },
            Some("control") => plan::control(self, args, turn).await,
            Some("save") => plan::save(self, args, turn).await,
            Some(old @ ("search" | "inspect" | "define" | "run")) => Err(format!(
                "`{old}` is retired: use {}",
                match old {
                    "search" => "`find`",
                    "inspect" => "`read` with `name`",
                    "define" => "`write` with `document`",
                    _ => "`write` with `from`, then `control` with `do` = start",
                }
            )),
            Some(other) => Err(format!(
                "`action`: `{other}` is not an action; use find, read, write, edit, fill, report, control or save"
            )),
            None => Err("`action`: is needed; use find, read, write, edit, fill, report, control or save".into()),
        }
    }
}

/// Who is calling, and the call's arguments without the machine's stamp.
/// The machine stamps every call of this tool with the origin of the turn that
/// proposed it (`sven_vocab::loop_calls::TURN_ORIGIN_ARG`); only a person's
/// turn is the person. A call with no stamp, or one this tool does not know,
/// has no authority of the person (fail closed). The stamp is removed so the
/// actions never see it as an argument.
fn split_origin(args: &Value) -> (sven_harness_spec::plan_author::Turn, Value) {
    use sven_harness_spec::plan_author::Turn;
    let mut args = args.clone();
    let origin = args
        .as_object_mut()
        .and_then(|o| o.remove(sven_vocab::loop_calls::TURN_ORIGIN_ARG));
    let turn = match origin.as_ref().and_then(Value::as_str) {
        Some("person") => Turn::Person,
        _ => Turn::Loop,
    };
    (turn, args)
}

/// A text argument that is present and not blank.
fn text(args: &Value, key: &str) -> Option<String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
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
            // A built-in package is laid out once in a private, uniquely
            // named directory (removed when it drops) and read as any
            // package is.
            let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
            let dir = scratch.path();
            for (rel, bytes) in files {
                let path = dir.join(rel);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            }
            sven_harness_spec::package::load_package(dir).map_err(|e| e.to_string())
        }
    }
}

#[async_trait]
impl Tool for LoopTool {
    fn name(&self) -> &str {
        "loop"
    }

    fn summary(&self) -> &str {
        schema::SUMMARY
    }

    fn description(&self) -> &str {
        schema::DESCRIPTION
    }

    fn parameters_schema(&self) -> Value {
        schema::parameters()
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ExecuteShell
    }

    /// What a call can do: reading, planning and reporting touch nothing
    /// outside the conversation (`ReadFile`); a call that needs the
    /// person's approval (a protected step removed or weakened, EDT-4; a
    /// step run again, RER-7) is gated as a command is; `save` writes a
    /// file.
    fn call_capability(&self, args: &Value) -> ToolCapability {
        match text(args, "action").as_deref() {
            Some("save") => ToolCapability::WriteFile,
            Some("control") if text(args, "do").as_deref() == Some("rerun") => {
                ToolCapability::ExecuteShell
            }
            Some("edit") if plan::edit_needs_approval(self, args) => ToolCapability::ExecuteShell,
            Some("find" | "read" | "write" | "edit" | "fill" | "report" | "control") => {
                ToolCapability::ReadFile
            }
            _ => self.kernel_capability(),
        }
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        match self.call(call).await {
            Ok(text) => ToolOutput::ok(&call.id, text),
            Err(why) => ToolOutput::err(&call.id, why),
        }
    }
}

#[cfg(test)]
mod tests;
