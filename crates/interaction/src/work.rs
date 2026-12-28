// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements oversight of autonomous agent work for its
// clients. If your team needs expertise in agent loops people can steer then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! The work tree (SL-SPEC-004 TUI-17): the conversation's loop runs with
//! their steps, the items of repeated steps, the attempts and the gates and
//! tasks that wait for the person, then the session's agents. Every row has
//! its state in words and, where it can be acted on, the selection that
//! `available_actions` takes, so each surface draws the same tree and
//! offers the same actions.

use serde::{Deserialize, Serialize};

use crate::actions::Selection;
use crate::snapshot::{
    AgentState, Attention, Conclusion, Lifecycle, RunView, Snapshot, StepStatus, StepView,
};

/// What a row of the tree is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkKind {
    Run,
    Step,
    Attempt,
    Gate,
    Task,
    Agent,
}

/// One row of the tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkRow {
    pub kind: WorkKind,
    /// 0 for a run or an agent, 1 for a step, 2 for what is under a step.
    pub depth: u8,
    pub label: String,
    /// `running`, `paused`, `completed`, `failed`, `retried`, `cancelled`,
    /// `superseded`, `stopped`, `done` or `needs you`.
    pub state: String,
    /// How far it is, when known: `2 of 5 steps done`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// What the detail pane shows of it, a line each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub detail: Vec<String>,
    /// What `available_actions` takes for it; none for an agent, which the
    /// person cannot act on one by one yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
    /// For an agent, its handle: a surface opens the agent's own session by
    /// it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

const NEEDS_YOU: &str = "needs you";

fn status_word(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Running => "running",
        StepStatus::Completed => "completed",
        StepStatus::Failed => "failed",
        StepStatus::Retried => "retried",
        StepStatus::Blocked => "blocked",
        StepStatus::Skipped => "skipped",
    }
}

fn run_state(run: &RunView) -> &'static str {
    match (run.lifecycle, run.conclusion) {
        (Lifecycle::Running, _) => "running",
        (Lifecycle::Paused, _) => "paused",
        (Lifecycle::Ended, Some(Conclusion::Completed)) => "completed",
        (Lifecycle::Ended, Some(Conclusion::Cancelled)) => "cancelled",
        (Lifecycle::Ended, Some(Conclusion::Superseded)) => "superseded",
        (Lifecycle::Ended, Some(Conclusion::Stopped)) => "stopped",
        (Lifecycle::Ended, _) => "failed",
    }
}

/// The attempts of each step execution, by step and item, in the order
/// the step first started.
fn grouped(run: &RunView) -> Vec<Vec<&StepView>> {
    let mut groups: Vec<Vec<&StepView>> = Vec::new();
    for s in &run.steps {
        match groups
            .iter_mut()
            .find(|g| g[0].key.step == s.key.step && g[0].key.item == s.key.item)
        {
            Some(g) => g.push(s),
            None => groups.push(vec![s]),
        }
    }
    groups
}

fn step_detail(s: &StepView) -> Vec<String> {
    let mut lines = vec![format!("{} step, attempt {}", s.primitive, s.key.attempt)];
    lines.extend(
        s.goal
            .as_ref()
            .map(|g| format!("goal: {} ({})", g.objective, g.status)),
    );
    lines.extend(s.reason.as_ref().map(|r| format!("reason: {r}")));
    lines
}

fn waiting_at<'a>(snapshot: &'a Snapshot, run: &str, step: &str) -> Vec<&'a Attention> {
    snapshot
        .attention
        .iter()
        .filter(|a| match a {
            Attention::Gate {
                run: r, step: s, ..
            }
            | Attention::Uncertain {
                run: r, step: s, ..
            } => r == run && s == step,
            _ => false,
        })
        .collect()
}

fn run_rows(snapshot: &Snapshot, run: &RunView, out: &mut Vec<WorkRow>) {
    let groups = grouped(run);
    let done = groups
        .iter()
        .filter(|g| g.last().is_some_and(|s| s.status == StepStatus::Completed))
        .count();
    let mut detail = vec![format!("plan {}", run.plan_digest)];
    detail.extend(run.reason.as_ref().map(|r| format!("reason: {r}")));
    detail.extend(
        run.continues
            .as_ref()
            .map(|c| format!("continues {c}, {} tasks carried", run.carried)),
    );
    detail.extend(
        run.continued_by
            .as_ref()
            .map(|c| format!("continued by {c}")),
    );
    out.push(WorkRow {
        kind: WorkKind::Run,
        depth: 0,
        label: format!("run {}", run.run),
        state: run_state(run).to_string(),
        progress: (!groups.is_empty()).then(|| format!("{done} of {} steps done", groups.len())),
        detail,
        selection: Some(Selection::Run {
            run: run.run.clone(),
        }),
        agent: None,
    });
    for group in groups {
        let Some(latest) = group.last() else {
            continue;
        };
        let waiting = waiting_at(snapshot, &run.run, &latest.key.step);
        let label = match &latest.key.item {
            Some(item) => format!("{} [{item}]", latest.key.step),
            None => latest.key.step.clone(),
        };
        out.push(WorkRow {
            kind: WorkKind::Step,
            depth: 1,
            label,
            state: if waiting.is_empty() {
                status_word(latest.status).to_string()
            } else {
                NEEDS_YOU.to_string()
            },
            progress: None,
            detail: step_detail(latest),
            selection: Some(Selection::Step {
                key: latest.key.clone(),
            }),
            agent: None,
        });
        if group.len() > 1 {
            for s in &group {
                out.push(WorkRow {
                    kind: WorkKind::Attempt,
                    depth: 2,
                    label: format!("attempt {}", s.key.attempt),
                    state: status_word(s.status).to_string(),
                    progress: None,
                    detail: step_detail(s),
                    selection: Some(Selection::Step { key: s.key.clone() }),
                    agent: None,
                });
            }
        }
        for a in waiting {
            let kind = match a {
                Attention::Gate { .. } => WorkKind::Gate,
                Attention::Uncertain { .. } => WorkKind::Task,
                _ => continue,
            };
            let (label, detail) = attention_detail(a);
            out.push(WorkRow {
                kind,
                depth: 2,
                label,
                state: NEEDS_YOU.to_string(),
                progress: None,
                detail,
                selection: Some(Selection::Attention { id: a.id() }),
                agent: None,
            });
        }
    }
}

/// What an item that waits for the person is, in a line, and what the
/// person needs to decide it (SL-SPEC-004 ATT-2), a line each: the same in
/// the work tree, the attention view and every surface.
#[must_use]
pub fn attention_detail(item: &Attention) -> (String, Vec<String>) {
    match item {
        Attention::Approval {
            tool, capability, ..
        } => (
            format!("approve {tool}"),
            vec![format!("the call needs: {capability}")],
        ),
        Attention::Question { questions, .. } => ("question".to_string(), questions.clone()),
        Attention::Gate {
            gate,
            instructions,
            evidence,
            role,
            subject,
            ..
        } => {
            let mut d = vec![instructions.clone()];
            d.extend(subject.as_ref().map(|s| format!("reviews: {}", s.of)));
            d.extend(role.as_ref().map(|r| format!("decided by: {r}")));
            d.extend(evidence.iter().map(|e| format!("evidence: {e}")));
            (format!("gate {gate}"), d)
        }
        Attention::Uncertain { step, task, .. } => (
            format!("task {task}"),
            vec![format!(
                "interrupted at {step}: did its effect happen? done, redo or skip"
            )],
        ),
    }
}

/// The tree of the conversation's work, runs first in the order they
/// started, then the agents.
#[must_use]
pub fn work_tree(snapshot: &Snapshot) -> Vec<WorkRow> {
    let mut out = Vec::new();
    for run in &snapshot.runs {
        run_rows(snapshot, run, &mut out);
    }
    for agent in snapshot.agents.values() {
        out.push(WorkRow {
            kind: WorkKind::Agent,
            depth: 0,
            label: format!("agent {}", agent.label),
            state: match agent.state {
                AgentState::Running => "running",
                AgentState::Done => "done",
                AgentState::Failed => "failed",
            }
            .to_string(),
            progress: None,
            detail: vec![format!("id {}", agent.id)],
            selection: None,
            agent: Some(agent.id.clone()),
        });
    }
    out
}
