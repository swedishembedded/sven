// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements clear, uncluttered interfaces for agent work
// for its clients. If your team needs expertise in presenting autonomous
// work so people can oversee it at a glance then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The typed objects of a conversation, which surfaces show as cards
//! (SL-SPEC-004 8.2). A card is one line when folded (VIS-2): a title, one
//! summary and a state word; its fields and actions are there when opened.

use serde::{Deserialize, Serialize};

use crate::actions::Action;
use crate::snapshot::{AgentState, Attention, Conclusion, Lifecycle, Snapshot, StepStatus};

/// The kinds of entity (SL-SPEC-004 8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntityKind {
    LoopRun,
    Plan,
    Goal,
    Agent,
    Artifact,
    Approval,
    Question,
    Review,
    Uncertain,
}

/// One entity, ready to be drawn as a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entity {
    pub kind: EntityKind,
    /// Stable across snapshots, the same in every surface.
    pub id: String,
    pub title: String,
    pub summary: String,
    /// One word for the state, never only a colour (VIS-3).
    pub state: String,
    /// What the card shows when opened, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<(String, String)>,
    /// Its primary actions, at most three (VIS-2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
}

/// The entities of `snapshot`, in the order a surface shows them: what waits
/// for the person first, then the work and what it made.
#[must_use]
pub fn entities(snapshot: &Snapshot) -> Vec<Entity> {
    let mut out: Vec<Entity> = snapshot.attention.iter().map(attention_entity).collect();
    if let Some(goal) = &snapshot.goal {
        out.push(Entity {
            kind: EntityKind::Goal,
            id: "goal".to_string(),
            title: goal.objective.clone(),
            summary: if goal.met_by_person {
                "Marked met by a person".to_string()
            } else {
                String::new()
            },
            state: goal.status.clone(),
            fields: goal
                .by
                .iter()
                .map(|by| ("By".to_string(), by.clone()))
                .collect(),
            actions: if goal.status == "active" {
                vec![Action::ChangeGoal, Action::MarkGoalMet, Action::ClearGoal]
            } else {
                Vec::new()
            },
        });
    }
    if !snapshot.todos.is_empty() {
        let done = snapshot.todos.iter().filter(|(_, d)| *d).count();
        out.push(Entity {
            kind: EntityKind::Plan,
            id: "todos".to_string(),
            title: "The agent's task list".to_string(),
            summary: format!("{done} of {} done", snapshot.todos.len()),
            state: if done == snapshot.todos.len() {
                "done"
            } else {
                "in progress"
            }
            .to_string(),
            fields: snapshot
                .todos
                .iter()
                .map(|(t, d)| ((if *d { "done" } else { "open" }).to_string(), t.clone()))
                .collect(),
            actions: Vec::new(),
        });
    }
    for run in &snapshot.runs {
        let done = run
            .steps
            .iter()
            .filter(|s| s.status == StepStatus::Completed)
            .count();
        let (state, summary) = match (run.lifecycle, run.conclusion) {
            (Lifecycle::Running, _) => (
                "running",
                run.current()
                    .map(|s| format!("Running {}", s.key.step))
                    .unwrap_or_default(),
            ),
            (Lifecycle::Paused, _) => ("paused", String::new()),
            (Lifecycle::Ended, Some(Conclusion::Superseded)) => (
                "continued",
                run.continued_by
                    .as_ref()
                    .map(|n| format!("Continued in run {n}"))
                    .unwrap_or_default(),
            ),
            (Lifecycle::Ended, Some(Conclusion::Completed)) => ("completed", String::new()),
            (Lifecycle::Ended, Some(Conclusion::Cancelled)) => ("cancelled", String::new()),
            (Lifecycle::Ended, _) => ("stopped", run.reason.clone().unwrap_or_default()),
        };
        let mut fields = vec![("Steps completed".to_string(), done.to_string())];
        if let Some(from) = &run.continues {
            fields.push((
                "Continues".to_string(),
                format!("{from} ({} tasks kept)", run.carried),
            ));
        }
        out.push(Entity {
            kind: EntityKind::LoopRun,
            id: format!("run:{}", run.run),
            title: format!("Run {}", run.run),
            summary,
            state: state.to_string(),
            fields,
            actions: match run.lifecycle {
                Lifecycle::Running => vec![Action::Pause, Action::ChangePlan, Action::Cancel],
                Lifecycle::Paused => vec![Action::Resume, Action::ChangePlan, Action::Cancel],
                Lifecycle::Ended => vec![Action::Open],
            },
        });
    }
    for agent in snapshot.agents.values() {
        out.push(Entity {
            kind: EntityKind::Agent,
            id: format!("agent:{}", agent.id),
            title: agent.label.clone(),
            summary: String::new(),
            state: match agent.state {
                AgentState::Running => "running",
                AgentState::Done => "done",
                AgentState::Failed => "failed",
            }
            .to_string(),
            fields: Vec::new(),
            actions: vec![Action::Open],
        });
    }
    for artifact in &snapshot.artifacts {
        out.push(Entity {
            kind: EntityKind::Artifact,
            id: format!("artifact:{}", artifact.digest),
            title: artifact.path.clone(),
            summary: artifact
                .version
                .clone()
                .map(|v| format!("Version {v}"))
                .unwrap_or_default(),
            state: "available".to_string(),
            fields: [
                ("Digest", Some(artifact.digest.clone())),
                ("Step", artifact.step.clone()),
            ]
            .into_iter()
            .filter_map(|(k, v)| v.map(|v| (k.to_string(), v)))
            .collect(),
            actions: vec![Action::Open],
        });
    }
    out
}

fn attention_entity(item: &Attention) -> Entity {
    let id = item.id();
    match item {
        Attention::Approval {
            tool, capability, ..
        } => Entity {
            kind: EntityKind::Approval,
            id,
            title: format!("Run {tool}?"),
            summary: capability.clone(),
            state: "waiting".to_string(),
            fields: Vec::new(),
            actions: vec![Action::Approve, Action::Reject],
        },
        Attention::Question { questions, .. } => Entity {
            kind: EntityKind::Question,
            id,
            title: questions.first().cloned().unwrap_or_default(),
            summary: if questions.len() > 1 {
                format!("{} more questions", questions.len() - 1)
            } else {
                String::new()
            },
            state: "waiting".to_string(),
            fields: questions
                .iter()
                .skip(1)
                .map(|q| ("Question".to_string(), q.clone()))
                .collect(),
            actions: vec![Action::Answer],
        },
        Attention::Gate {
            gate,
            instructions,
            evidence,
            role,
            ..
        } => Entity {
            kind: EntityKind::Review,
            id,
            title: gate.clone(),
            summary: instructions.clone(),
            state: "waiting".to_string(),
            fields: role
                .iter()
                .map(|r| ("Decided by".to_string(), r.clone()))
                .chain(evidence.iter().map(|e| ("Evidence".to_string(), e.clone())))
                .collect(),
            actions: vec![Action::Approve, Action::Reject, Action::Block],
        },
        Attention::Uncertain { task, .. } => Entity {
            kind: EntityKind::Uncertain,
            id,
            title: format!("Did {task} happen?"),
            summary:
                "The connection was lost while it ran; sven cannot confirm whether it took effect."
                    .to_string(),
            state: "waiting".to_string(),
            fields: Vec::new(),
            actions: vec![
                Action::ResolveDone,
                Action::ResolveRedo,
                Action::ResolveSkip,
            ],
        },
    }
}
