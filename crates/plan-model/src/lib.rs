// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements live views of long-running agent work for
// its clients. If your team needs expertise in presenting what an agent
// program is doing while it runs then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The pure model a client draws a loop with (UI-3).
//!
//! A revision is drawn from its plan view
//! ([`sven_harness_spec::plan_view`]). This crate adds what changes while
//! people work on it:
//!
//! * [`project_run`]: a run's journal entries ([`sven_journal`]) projected
//!   onto the plan view's nodes. Each entry names a compiled step; the plan
//!   view says which node stands for that step.
//! * [`diff_revisions`]: two revisions compared task by task through the
//!   digests of their definitions.
//!
//! Both are pure functions of their inputs, so the terminal, a browser and
//! an editor show the same states for the same journal.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sven_harness_spec::plan_view::PlanView;
use sven_journal::{AttemptOutcome, Body, Entry, RunConclusion};

/// What a node is doing in a run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeStatus {
    /// Not reached yet.
    #[default]
    Pending,
    /// One of its steps is running, or a node it holds is.
    Running,
    /// Its last attempt completed, or its check passed.
    Passed,
    /// Its last attempt failed, or its check failed.
    Failed,
    /// Its last attempt is asked again.
    Retrying,
    /// The run ended while it was running.
    Stopped,
}

/// How a run stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    /// The journal has no such run.
    #[default]
    NotStarted,
    Running,
    Completed,
    Failed,
    Cancelled,
    Superseded,
    /// A bound stopped it; it can be resumed.
    Stopped,
}

/// One node's state in a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeState {
    pub status: NodeStatus,
    /// The attempts its steps started.
    pub attempts: u64,
    /// Loop items whose attempt completed here.
    pub items_completed: u64,
    /// Loop items whose attempt failed here.
    pub items_failed: u64,
    /// The item its step is on, for a loop body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// For a check: the last verdict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
    /// Why its last attempt failed or was retried.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A run projected onto a plan view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunState {
    /// The run shown; none when the journal has none.
    pub run: Option<String>,
    pub status: RunStatus,
    /// Why it ended, when it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The state of every node the run reached, by node id. A node that is
    /// not here is pending.
    pub nodes: BTreeMap<String, NodeState>,
}

/// Projects the run `run` (the last run the journal starts when `None`)
/// onto `view`. Entries of other runs, kinds this release does not know and
/// steps the view does not have are skipped.
#[must_use]
pub fn project_run(view: &PlanView, entries: &[Entry], run: Option<&str>) -> RunState {
    let shown = run.map(str::to_string).or_else(|| {
        entries.iter().rev().find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })
    });
    let Some(shown) = shown else {
        return RunState::default();
    };
    let node_of: BTreeMap<&str, &str> = view
        .nodes
        .iter()
        .flat_map(|n| n.steps.iter().map(move |s| (s.as_str(), n.id.as_str())))
        .collect();
    let mut state = RunState {
        run: Some(shown.clone()),
        ..RunState::default()
    };
    for entry in entries {
        apply(&mut state, &node_of, &shown, &entry.body);
    }
    roll_up(view, &mut state);
    state
}

fn apply(state: &mut RunState, node_of: &BTreeMap<&str, &str>, shown: &str, body: &Body) {
    match body {
        Body::RunStarted { run, .. } if run == shown => {
            state.status = RunStatus::Running;
            state.reason = None;
        }
        Body::StepStarted {
            run,
            step,
            item,
            attempt,
            ..
        } if run == shown => {
            if let Some(node) = node_mut(&mut state.nodes, node_of, step) {
                node.status = NodeStatus::Running;
                node.attempts = attempt.unwrap_or(node.attempts + 1).max(node.attempts);
                node.item.clone_from(item);
            }
        }
        Body::AttemptEnded {
            run,
            step,
            outcome,
            item,
            reason,
            ..
        } if run == shown => {
            if let Some(node) = node_mut(&mut state.nodes, node_of, step) {
                let (status, counted) = match outcome {
                    AttemptOutcome::Completed | AttemptOutcome::Skipped => {
                        (NodeStatus::Passed, &mut node.items_completed)
                    }
                    AttemptOutcome::Failed => (NodeStatus::Failed, &mut node.items_failed),
                    AttemptOutcome::Retried | AttemptOutcome::Unknown => {
                        node.status = NodeStatus::Retrying;
                        node.reason.clone_from(reason);
                        return;
                    }
                };
                if item.is_some() {
                    *counted += 1;
                }
                node.status = status;
                node.reason.clone_from(reason);
            }
        }
        Body::GateVerdict {
            run, step, passed, ..
        } if run == shown => {
            if let Some(node) = node_mut(&mut state.nodes, node_of, step) {
                node.status = if *passed {
                    NodeStatus::Passed
                } else {
                    NodeStatus::Failed
                };
                node.passed = Some(*passed);
            }
        }
        Body::RunEnded {
            run,
            conclusion,
            reason,
            ..
        } if run == shown => {
            state.status = match conclusion {
                RunConclusion::Completed => RunStatus::Completed,
                RunConclusion::Failed | RunConclusion::Unknown => RunStatus::Failed,
                RunConclusion::Cancelled => RunStatus::Cancelled,
                RunConclusion::Superseded => RunStatus::Superseded,
                RunConclusion::Stopped => RunStatus::Stopped,
            };
            state.reason.clone_from(reason);
            for node in state.nodes.values_mut() {
                if matches!(node.status, NodeStatus::Running | NodeStatus::Retrying) {
                    node.status = NodeStatus::Stopped;
                }
            }
        }
        _ => {}
    }
}

/// The state of the node that stands for `step`, when the view has it.
fn node_mut<'s>(
    nodes: &'s mut BTreeMap<String, NodeState>,
    node_of: &BTreeMap<&str, &str>,
    step: &str,
) -> Option<&'s mut NodeState> {
    let id = node_of.get(step)?;
    Some(nodes.entry((*id).to_string()).or_default())
}

/// A node whose own steps have not started runs while a node it holds runs.
fn roll_up(view: &PlanView, state: &mut RunState) {
    let parent: BTreeMap<&str, &str> = view
        .nodes
        .iter()
        .filter_map(|n| Some((n.id.as_str(), n.parent.as_deref()?)))
        .collect();
    let running: Vec<String> = state
        .nodes
        .iter()
        .filter(|(_, n)| matches!(n.status, NodeStatus::Running | NodeStatus::Retrying))
        .map(|(id, _)| id.clone())
        .collect();
    for id in running {
        let mut at = id.as_str();
        while let Some(up) = parent.get(at) {
            let node = state.nodes.entry((*up).to_string()).or_default();
            if matches!(node.status, NodeStatus::Pending | NodeStatus::Passed) {
                node.status = NodeStatus::Running;
            }
            at = up;
        }
    }
}

/// Two revisions compared by task: by name, through the digest of each
/// task's definition (a loop's includes its body).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionDiff {
    /// Tasks only the newer revision has.
    pub added: Vec<String>,
    /// Tasks only the older revision has.
    pub removed: Vec<String>,
    /// Tasks both have whose definition differs.
    pub changed: Vec<String>,
    /// Tasks both have with the same definition.
    pub unchanged: Vec<String>,
}

/// How `after` differs from `before`, each list in name order.
#[must_use]
pub fn diff_revisions(before: &PlanView, after: &PlanView) -> RevisionDiff {
    let digests = |view: &PlanView| -> BTreeMap<String, String> {
        view.nodes
            .iter()
            .filter_map(|n| Some((n.id.clone(), n.digest.clone()?)))
            .collect()
    };
    let (old, new) = (digests(before), digests(after));
    let names: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let mut diff = RevisionDiff::default();
    for name in names {
        let list = match (old.get(name), new.get(name)) {
            (None, Some(_)) => &mut diff.added,
            (Some(_), None) => &mut diff.removed,
            (Some(a), Some(b)) if a != b => &mut diff.changed,
            _ => &mut diff.unchanged,
        };
        list.push(name.clone());
    }
    diff
}
