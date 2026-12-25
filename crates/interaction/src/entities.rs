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
use sven_vocab::EntityRef;

use crate::snapshot::{AgentState, Attention, Conclusion, Lifecycle, Part, Snapshot, StepStatus};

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
    Loop,
    Result,
    Repository,
    CodeChanges,
    /// An object whose kind a client does not know: shown with its title,
    /// the label its service gives it and its link (ENT-2, ENT-3).
    Reference,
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
    /// The message the card belongs to, when it came from one (a tool's
    /// result): a surface draws it there in the transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Where the object is: a URL or a path, which Open goes to (ENT-5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// The tool call whose result named it, when one did: a surface draws
    /// the card under that call (TUI-8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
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
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
        });
    }
    for message in &snapshot.messages {
        for part in &message.parts {
            if let Part::Tool(call) = part {
                out.extend(
                    call.entities
                        .iter()
                        .map(|e| tool_entity(e, &message.key, &call.call_id)),
                );
            }
        }
    }
    out
}

/// A card for an entity a tool result named.
fn tool_entity(e: &EntityRef, anchor: &str, call: &str) -> Entity {
    let kind = match e.kind.as_str() {
        "loop" => EntityKind::Loop,
        "loop_run" => EntityKind::LoopRun,
        "artifact" => EntityKind::Artifact,
        "result" => EntityKind::Result,
        "repository" => EntityKind::Repository,
        "code_changes" => EntityKind::CodeChanges,
        "plan" => EntityKind::Plan,
        _ => EntityKind::Reference,
    };
    let summary = match (kind, e.label.is_empty()) {
        (EntityKind::Reference, false) if e.summary.is_empty() => e.label.clone(),
        (EntityKind::Reference, false) => format!("{}: {}", e.label, e.summary),
        _ => e.summary.clone(),
    };
    let mut actions: Vec<Action> = e
        .actions
        .iter()
        .filter_map(|a| serde_json::from_value(serde_json::Value::String(a.clone())).ok())
        .collect();
    if e.link.is_some() && !actions.contains(&Action::Open) {
        actions.insert(0, Action::Open);
    }
    actions.truncate(3);
    Entity {
        kind,
        id: format!("{}:{}", e.kind, e.id),
        title: e.title.clone(),
        summary,
        state: e.state.clone(),
        fields: e
            .fields
            .iter()
            .map(|f| (f.label.clone(), f.value.clone()))
            .collect(),
        actions,
        anchor: Some(anchor.to_string()),
        link: e.link.clone(),
        call: Some(call.to_string()),
    }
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
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
        },
        Attention::Gate {
            gate,
            instructions,
            evidence,
            role,
            subject,
            ..
        } => Entity {
            kind: EntityKind::Review,
            id,
            title: gate.clone(),
            summary: instructions.clone(),
            state: "waiting".to_string(),
            fields: subject
                .iter()
                .map(|s| ("Reviewing".to_string(), s.of.clone()))
                .chain(role.iter().map(|r| ("Decided by".to_string(), r.clone())))
                .chain(evidence.iter().map(|e| ("Evidence".to_string(), e.clone())))
                .collect(),
            actions: vec![Action::Approve, Action::Reject, Action::Block],
            anchor: None,
            call: None,
            link: None,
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
            anchor: None,
            call: None,
            link: None,
        },
    }
}
