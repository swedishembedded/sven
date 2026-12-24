// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The plan view: a compiled revision as a graph a client can draw without
//! reading YAML.
//!
//! A workflow lowers to many generated steps per authored task. The plan
//! view folds them back into the author's units: one node per task (an agent
//! turn, a model-only turn, a command, a `use` of an imported workflow, a
//! `for_each` or `until` loop), one per check a task or the workflow runs, one for a
//! task's repairs and one for its publication, plus the run's start and its
//! success condition. Each node names its stable id, its parent, the
//! generated steps it stands for (from the plan's source map), where it is
//! written in the document and, for a task, the digest of its definition.
//! Execution edges are the plan's own step edges between nodes; data
//! bindings are what a task or an output reads from inputs, variables and
//! earlier tasks. The view's JSON Schema is [`PLAN_VIEW_SCHEMA`].
//!
//! Swedish Embedded AB implements reviewable, declarative agent workflows for
//! its clients. If your team needs expertise in presenting what a
//! long-running agent job does before and while it runs then you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::bundle::HarnessBundle;
use crate::error::HarnessError;
use crate::expr::{Path, Template};
use crate::plan::HarnessPlan;
use crate::source_map::SourceRef;
use crate::vars::VarUse;
use crate::workflow::{Check, TaskSpec, WorkflowSpec};

/// The plan-view format, carried in every view.
pub const PLAN_VIEW_FORMAT: &str = "sven-plan-view/1";

/// The JSON Schema (draft 2020-12) of [`PlanView`], as committed beside the
/// document schema. A test holds it equal to the types.
pub const PLAN_VIEW_SCHEMA: &str = include_str!("../schema/plan-view.schema.json");

/// The id of the node that holds the steps run before the first task.
pub const START_NODE: &str = "$start";
/// The id of the node that holds the workflow's own success checks and the
/// run's completion.
pub const SUCCESS_NODE: &str = "$success";

/// A compiled revision, as clients draw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanView {
    /// Always [`PLAN_VIEW_FORMAT`].
    pub format: String,
    /// The workflow's name.
    pub name: String,
    /// The workflow's description, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The digest of the compiled main plan.
    pub plan_digest: String,
    /// The digest of the revision: the main document, its imports and its
    /// resources.
    pub bundle_digest: String,
    /// The node a run starts in.
    pub entry: String,
    /// The declared inputs, by name order.
    pub inputs: Vec<Field>,
    /// The declared outputs, by name order.
    pub outputs: Vec<Field>,
    /// The run variables, by name order.
    pub variables: Vec<Field>,
    /// Every node: the top-level tasks in document order, each followed by
    /// its descendants, then the success node.
    pub nodes: Vec<Node>,
    /// The ways a run moves from one node to another.
    pub edges: Vec<ExecutionEdge>,
    /// What reads what: inputs, variables and task outputs into tasks and
    /// declared outputs.
    pub bindings: Vec<Binding>,
}

/// A declared input, output or variable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Its name.
    pub name: String,
    /// Its type: `string`, `number`, `boolean`, `json` or `file`.
    #[serde(rename = "type")]
    pub ty: String,
    /// Whether a run must be given it (inputs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// What it is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// What a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    /// A task whose agent works with tools.
    Agent,
    /// A single model turn with no tools (`model_only`).
    Model,
    /// A task that runs an imported workflow (`use`).
    Use,
    /// A task whose work is a trusted command, not a model turn (`command`).
    Command,
    /// A task repeated once per item of a collection (`for_each`).
    ForEach,
    /// A task repeated until a metric holds (`until`).
    Until,
    /// A check: a gate, file or metric that decides whether its parent
    /// succeeded.
    Check,
    /// A check whose verdict a person gives (a person gate): the run waits
    /// for the answer there.
    Person,
    /// The repair turns a failed check of its parent earns.
    Repair,
    /// The files its parent hands the host when it finishes.
    Publish,
    /// What runs before the first task.
    Start,
    /// The workflow's success condition and the run's completion.
    Success,
}

/// One unit of the graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Node {
    /// Stable id: a task's name; `<task>/check/<check>`, `<task>/repair` or
    /// `<task>/publish` under a task; [`START_NODE`], [`SUCCESS_NODE`] and
    /// `$success/check/<check>` for the workflow's own.
    pub id: String,
    /// What it is.
    pub kind: NodeKind,
    /// The id of the node that holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The ids of the nodes it holds, in the order a run reaches them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<String>,
    /// The digest of an authored task's definition (task nodes only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Where it is written in the main document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceLocation>,
    /// For a check: whether a failure fails its task (`false` for a check
    /// that is only recorded).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    /// For a `use` task: the alias, the imported workflow's name and the
    /// digest of its plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub import: Option<ImportRef>,
    /// The definition as written, as JSON: a task's own keys without its
    /// `do:` body, a named gate's definition, a task's `repair` block or its
    /// `publish` list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition: Option<Value>,
    /// The ids of the compiled steps it stands for, in the order a run
    /// reaches them.
    pub steps: Vec<String>,
}

/// Where a node is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SourceLocation {
    /// The key path the edit operations address it by (`tasks.implement`,
    /// `gates.test`, `tasks.implement.repair`).
    pub path: String,
    /// The JSON Pointer of the same place in the document's JSON form
    /// (`/workflow/1`).
    pub pointer: String,
    /// The 1-based line of the main document where it starts, when it can be
    /// found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
}

/// The workflow a `use` task runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportRef {
    /// The alias in `imports:`.
    pub alias: String,
    /// The path as written.
    pub path: String,
    /// The imported workflow's name.
    pub harness: String,
    /// The digest of its compiled plan.
    pub plan_digest: String,
}

/// A way a run moves from one node to another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExecutionEdge {
    /// The node it leaves.
    pub from: String,
    /// The node it enters.
    pub to: String,
    /// The outcome that takes it: `passes`, `fails`, `blocked`, `true`,
    /// `false`, `body`, `done`, `exhausted`; empty for an unconditional one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// A value one place reads from another.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    /// What is read: a task id, `$input/<name>` or `$variable/<name>`.
    pub from: String,
    /// What reads it: a task id, `$output/<name>`, or `$variable/<name>` for
    /// a task that may set the variable.
    pub to: String,
    /// The path as written (`tasks.plan.output.goal`, `inputs.repo`).
    pub path: String,
}

/// The plan view of the revision `bundle`.
///
/// # Errors
///
/// Everything [`HarnessBundle::compile`] refuses.
pub fn plan_view(bundle: &HarnessBundle) -> Result<PlanView, HarnessError> {
    crate::resources::check(&bundle.resources)?;
    let package = crate::package::compile_package(&bundle.document, &bundle.imports)?;
    let raw: serde_yaml::Value =
        serde_yaml::from_str(&bundle.document).map_err(|e| HarnessError::Parse(e.to_string()))?;
    let raw = crate::yaml_to_json(&raw)?;
    let workflow = crate::parse::parse_workflow(raw.clone())?;
    let plan = &package.plan;
    let mut builder = Builder {
        plan,
        raw: &raw,
        text: &bundle.document,
        workflow: &workflow,
        nodes: Vec::new(),
        index: BTreeMap::new(),
    };
    for (at, task) in workflow.workflow.iter().enumerate() {
        builder.add_task(task, None, &format!("/workflow/{at}"));
    }
    let imports: BTreeMap<&str, &HarnessPlan> = package
        .imports
        .iter()
        .map(|(path, plan)| (path.as_str(), plan))
        .collect();
    for task in workflow.all_tasks() {
        let Some(alias) = &task.use_import else {
            continue;
        };
        let Some(written) = workflow.imports.get(alias) else {
            continue;
        };
        let child = crate::package::resolve_import("", written)
            .ok()
            .and_then(|path| imports.get(path.as_str()).copied());
        if let (Some(child), Some(node)) = (child, builder.node_mut(&task.name)) {
            node.import = Some(ImportRef {
                alias: alias.clone(),
                path: written.clone(),
                harness: child.name.clone(),
                plan_digest: child.digest.clone(),
            });
        }
    }
    let order = plan.walk_order();
    for id in &order {
        builder.place_step(id);
    }
    let edges = builder.edges(&order);
    let entry = node_of(plan, &plan.entry);
    let bindings = bindings(&raw, &workflow);
    Ok(PlanView {
        format: PLAN_VIEW_FORMAT.to_string(),
        name: plan.name.clone(),
        description: workflow.description.clone(),
        plan_digest: plan.digest.clone(),
        bundle_digest: bundle.digest(),
        entry,
        inputs: fields(
            plan.inputs
                .iter()
                .flatten()
                .map(|(name, v)| (name, &v.ty, Some(v.required), v.description.clone())),
        ),
        outputs: fields(
            workflow
                .outputs
                .iter()
                .flatten()
                .map(|(name, o)| (name, &o.ty, None, o.description.clone())),
        ),
        variables: fields(
            plan.variables
                .iter()
                .map(|(name, v)| (name, &v.ty, None, v.description.clone())),
        ),
        nodes: builder.nodes,
        edges,
        bindings,
    })
}

fn fields<'a>(
    declared: impl Iterator<Item = (&'a String, &'a crate::IOType, Option<bool>, Option<String>)>,
) -> Vec<Field> {
    declared
        .map(|(name, ty, required, description)| Field {
            name: name.clone(),
            ty: serde_json::to_value(ty)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            required,
            description,
        })
        .collect()
}

/// The node a compiled step belongs to.
fn node_of(plan: &HarnessPlan, step: &str) -> String {
    let Some(origin) = plan.source_map.get(step) else {
        return SUCCESS_NODE.to_string();
    };
    node_of_origin(origin)
}

fn node_of_origin(origin: &SourceRef) -> String {
    let owner = origin.task.as_deref().unwrap_or(SUCCESS_NODE);
    match (origin.role.as_str(), origin.check.as_deref()) {
        ("check" | "failure", Some(check)) => format!("{owner}/check/{check}"),
        ("repair", _) => format!("{owner}/repair"),
        ("publish", _) => format!("{owner}/publish"),
        ("agent_system", _) => START_NODE.to_string(),
        _ => owner.to_string(),
    }
}

struct Builder<'a> {
    plan: &'a HarnessPlan,
    raw: &'a Value,
    text: &'a str,
    workflow: &'a WorkflowSpec,
    nodes: Vec<Node>,
    index: BTreeMap<String, usize>,
}

impl Builder<'_> {
    fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.index.get(id).map(|at| &mut self.nodes[*at])
    }

    fn push(&mut self, node: Node) {
        if let Some(parent) = node.parent.clone() {
            if let Some(parent) = self.node_mut(&parent) {
                parent.children.push(node.id.clone());
            }
        }
        self.index.insert(node.id.clone(), self.nodes.len());
        self.nodes.push(node);
    }

    fn add_task(&mut self, task: &TaskSpec, parent: Option<&str>, pointer: &str) {
        let kind = if task.use_import.is_some() {
            NodeKind::Use
        } else if task.for_each.is_some() {
            NodeKind::ForEach
        } else if task.until.is_some() {
            NodeKind::Until
        } else if task.command.is_some() {
            NodeKind::Command
        } else if task.model_only {
            NodeKind::Model
        } else {
            NodeKind::Agent
        };
        let mut definition = json_at(self.raw, pointer).cloned();
        if let Some(Value::Object(map)) = definition.as_mut() {
            map.remove("do");
        }
        self.push(Node {
            id: task.name.clone(),
            kind,
            parent: parent.map(str::to_string),
            children: Vec::new(),
            digest: self.plan.task_digests.get(&task.name).cloned(),
            source: Some(SourceLocation {
                path: format!("tasks.{}", task.name),
                pointer: pointer.to_string(),
                line: line_of_task(self.text, &task.name),
            }),
            required: None,
            import: None,
            definition,
            steps: Vec::new(),
        });
        for (at, child) in task.body.iter().enumerate() {
            self.add_task(child, Some(&task.name), &format!("{pointer}/do/{at}"));
        }
    }

    /// Files the step `id` under its node, creating a check, repair,
    /// publish, start or success node the first time one is reached.
    fn place_step(&mut self, id: &str) {
        let node = node_of(self.plan, id);
        if !self.index.contains_key(&node) {
            let origin = self.plan.source_map.get(id);
            let owner = origin
                .and_then(|o| o.task.clone())
                .unwrap_or_else(|| SUCCESS_NODE.to_string());
            if owner == SUCCESS_NODE && node != SUCCESS_NODE && !self.index.contains_key(&owner) {
                self.place_success();
            }
            let created = self.derived_node(&node, &owner, origin);
            self.push(created);
        }
        if let Some(node) = self.node_mut(&node) {
            node.steps.push(id.to_string());
        }
    }

    fn place_success(&mut self) {
        let node = self.derived_node(SUCCESS_NODE, SUCCESS_NODE, None);
        self.push(node);
    }

    fn derived_node(&self, id: &str, owner: &str, origin: Option<&SourceRef>) -> Node {
        let task = self
            .workflow
            .all_tasks()
            .into_iter()
            .find(|t| t.name == owner);
        let pointer = self.task_pointer(owner).unwrap_or_default();
        let under_task = |key: &str| {
            let definition = json_at(self.raw, &pointer)
                .and_then(|t| t.get(key))
                .cloned();
            let source = location(&format!("tasks.{owner}.{key}"), &format!("{pointer}/{key}"));
            (Some(source), definition)
        };
        let (kind, source, definition, required) = if id == START_NODE {
            (
                NodeKind::Start,
                Some(location("agent.system", "/agent/system")),
                None,
                None,
            )
        } else if id == SUCCESS_NODE {
            (
                NodeKind::Success,
                Some(location("success", "/success")),
                None,
                None,
            )
        } else if id.ends_with("/repair") {
            let (source, definition) = under_task("repair");
            (NodeKind::Repair, source, definition, None)
        } else if id.ends_with("/publish") {
            let (source, definition) = under_task("publish");
            (NodeKind::Publish, source, definition, None)
        } else {
            let check = origin.and_then(|o| o.check.as_deref()).unwrap_or_default();
            let gate = self.raw.get("gates").and_then(|g| g.get(check));
            let soft = task.is_some_and(|t| {
                t.verify
                    .iter()
                    .any(|v| matches!(v, Check::Soft(name) if name == check))
            });
            let source = gate
                .is_some()
                .then(|| location(&format!("gates.{check}"), &format!("/gates/{check}")));
            let kind = if gate.is_some_and(|g| g.get("person").is_some()) {
                NodeKind::Person
            } else {
                NodeKind::Check
            };
            (kind, source, gate.cloned(), Some(!soft))
        };
        Node {
            id: id.to_string(),
            kind,
            parent: (id != START_NODE && id != SUCCESS_NODE).then(|| owner.to_string()),
            children: Vec::new(),
            digest: None,
            source,
            required,
            import: None,
            definition,
            steps: Vec::new(),
        }
    }

    /// The JSON Pointer of the task named `task`.
    fn task_pointer(&self, task: &str) -> Option<String> {
        let node = &self.nodes[*self.index.get(task)?];
        Some(node.source.as_ref()?.pointer.clone())
    }

    fn edges(&self, order: &[&str]) -> Vec<ExecutionEdge> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for id in order {
            let Some(step) = self.plan.step(id) else {
                continue;
            };
            let from = node_of(self.plan, id);
            for edge in step.primitive.edges() {
                let to = node_of(self.plan, edge.to);
                if to != from && seen.insert((from.clone(), to.clone(), edge.label)) {
                    out.push(ExecutionEdge {
                        from: from.clone(),
                        to,
                        label: edge.label.to_string(),
                    });
                }
            }
        }
        out
    }
}

fn location(path: &str, pointer: &str) -> SourceLocation {
    SourceLocation {
        path: path.to_string(),
        pointer: pointer.to_string(),
        line: None,
    }
}

fn json_at<'v>(value: &'v Value, pointer: &str) -> Option<&'v Value> {
    value.pointer(pointer)
}

/// The line a task named `name` starts on: the line of its `name:` key
/// written in block style. A task written in flow style has none.
fn line_of_task(text: &str, name: &str) -> Option<u64> {
    text.lines().enumerate().find_map(|(at, line)| {
        let rest = line.trim_start().trim_start_matches('-').trim_start();
        let value = rest.strip_prefix("name:")?.trim();
        let value = value.trim_matches(|c| c == '"' || c == '\'');
        (value == name).then(|| at as u64 + 1)
    })
}

/// Every reading of an input, a variable or an earlier task's output, by the
/// tasks and the declared outputs.
fn bindings(raw: &Value, workflow: &WorkflowSpec) -> Vec<Binding> {
    let tasks: BTreeSet<&str> = workflow
        .all_tasks()
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    let mut out = BTreeSet::new();
    let read = |value: &Value, reader: &str, out: &mut BTreeSet<Binding>| {
        let mut paths = Vec::new();
        paths_in(value, &mut paths);
        for path in paths {
            let segments = path.segments();
            let from = match (segments[0].as_str(), segments.get(1)) {
                ("tasks", Some(task)) if tasks.contains(task.as_str()) && task != reader => {
                    task.clone()
                }
                ("inputs", Some(input)) => format!("$input/{input}"),
                _ => continue,
            };
            out.insert(Binding {
                from,
                to: reader.to_string(),
                path: path.as_text(),
            });
        }
    };
    let mut written = BTreeMap::new();
    crate::task_digest::collect_raw_tasks(raw.get("workflow"), &mut written);
    for task in workflow.all_tasks() {
        if let Some(mut value) = written.get(task.name.as_str()).cloned() {
            if let Value::Object(map) = &mut value {
                map.remove("do");
            }
            read(&value, &task.name, &mut out);
        }
        for (variable, access) in &task.vars {
            out.insert(Binding {
                from: format!("$variable/{variable}"),
                to: task.name.clone(),
                path: format!("variables.{variable}"),
            });
            if !matches!(access, VarUse::Read) {
                out.insert(Binding {
                    from: task.name.clone(),
                    to: format!("$variable/{variable}"),
                    path: format!("variables.{variable}"),
                });
            }
        }
    }
    for (name, output) in raw
        .get("outputs")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        read(output, &format!("$output/{name}"), &mut out);
    }
    out.into_iter().collect()
}

/// The paths every string in `value` reads: its template holes, or the
/// string itself when it is a bare path (a condition's form).
fn paths_in(value: &Value, out: &mut Vec<Path>) {
    match value {
        Value::String(text) => {
            if text.contains("{{") {
                if let Ok(template) = Template::parse(text) {
                    out.extend(template.paths().into_iter().cloned());
                }
            } else if let Ok(path) = Path::parse(text.trim_start_matches('!').trim()) {
                if path.segments().len() > 1 && !text.contains(char::is_whitespace) {
                    out.push(path);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| paths_in(v, out)),
        Value::Object(map) => map.values().for_each(|v| paths_in(v, out)),
        _ => {}
    }
}
