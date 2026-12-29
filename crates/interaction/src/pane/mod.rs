// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The loop pane of a conversation (SL-SPEC-014 section 17): the header, the
//! rows, the fields and the actions, as one function of the snapshot. No
//! surface derives a step's state, a mark or an action itself.
//!
//! The plan comes from the journal's last accepted revision (its outline),
//! the values from the fills, and what became of each step from the run's
//! step executions, so everything here is computed from the journal alone.

mod fields;
mod header;
mod menu;
mod rows;

use serde::{Deserialize, Serialize};
use sven_vocab::loop_plan::{ChangedBy, StepKind, ValueSource};

use crate::actions::{Action, Availability, Capabilities};
use crate::snapshot::{Conclusion, Lifecycle, Snapshot, StepStatus, VerdictView};

pub(crate) use rows::is_check_step;
use rows::Ctx;

/// Items listed in a for-each row before the rest is counted (PAN-11).
pub const ITEMS_LISTED: usize = 20;

/// The state of the conversation's loop (section 8.3). A conversation with no
/// loop has no pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopState {
    Ready,
    Running,
    Paused,
    Blocked,
    Completed,
    Cancelled,
}

/// The state of a step's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RowState {
    Pending,
    /// A field the step reads has no value yet.
    WaitingForValues,
    Running,
    /// Its checks run, or the machine asked the model to confirm (8.3).
    Checking,
    /// A check failed and the model is fixing what it reported (8.3).
    Repairing,
    Blocked,
    Completed,
    Failed,
    Skipped,
}

/// What a check of a step says (PAN-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckVerdict {
    /// It did not run yet.
    Pending,
    Running,
    Passed,
    Failed,
}

/// A check of a step with its last verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRow {
    pub name: String,
    pub verdict: CheckVerdict,
}

/// One attempt of a step: what became of it, and where to open it (PAN-12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptRow {
    /// From 1.
    pub attempt: u64,
    pub outcome: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<VerdictView>,
    /// The nested thread of the attempt, for a step with a context of its
    /// own: open it with [`crate::Model::new`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
}

/// A button: the action, its label, and whether it works now and why not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    pub action: Action,
    pub label: String,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One item of a for-each.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRow {
    pub id: String,
    pub state: RowState,
}

/// What a for-each row counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemCounts {
    /// The items the list holds, when known; else the ones seen.
    pub total: usize,
    pub done: usize,
    pub running: usize,
    pub blocked: usize,
    pub failed: usize,
}

/// One step of the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneRow {
    /// From 1, in the plan's order.
    pub number: usize,
    pub name: String,
    pub title: String,
    pub kind: StepKind,
    /// The grey line under the title.
    pub line: String,
    /// The whole prompt or command (PAN-12).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// The `done` text (PAN-12).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub done: String,
    pub state: RowState,
    /// The latest attempt, from 1; 0 before the first.
    pub attempt: u64,
    /// Completed, but a step it takes its input from ran again since.
    pub stale: bool,
    pub protected: bool,
    /// The step's own verdict, once it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<VerdictView>,
    /// A Completed step that nothing checked: no check passed and no command
    /// decided it ("done, not checked").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub not_checked: bool,
    /// The step's checks, each with its last verdict.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<CheckRow>,
    /// Every attempt, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<AttemptRow>,
    /// The time the step took, all attempts and checks together; for a
    /// for-each, all its items' steps together.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Who last changed the step and in which revision of the plan: "by you"
    /// for a person, "by sven" for the model. A surface highlights a row
    /// whose `changed_in` is the pane's `revision` (PAN-15).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<ChangedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_in: Option<u64>,
    /// For a for-each: the steps of its body, once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body: Vec<PaneRow>,
    /// For a for-each: the items to list (PAN-11).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counts: Option<ItemCounts>,
    pub actions: Vec<Availability>,
}

/// A field's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FieldState {
    Filled {
        value: String,
        source: ValueSource,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_at: Option<String>,
    },
    /// No value: who is expected to give it and when (FLD-7).
    Waiting { who: String },
}

/// One chip of the "Values" line (PAN-17).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneField {
    pub name: String,
    pub description: String,
    pub required: bool,
    #[serde(flatten)]
    pub state: FieldState,
    /// A person can still change it: no step that reads it has started.
    pub can_change: bool,
    /// The for-each that began and read this field as its list: the list is
    /// frozen from then on (FLD-10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen_by: Option<String>,
}

/// The pane's header (section 17.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneHeader {
    pub name: String,
    pub state: LoopState,
    pub steps: usize,
    /// The step the loop stands at, from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<usize>,
    pub caption: String,
    pub main: Control,
    /// The model is writing the plan in the turn in flight (the revisions
    /// arrive while it works, O-09).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub building: bool,
    /// The journal is still being read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
    /// How long the latest run took, from its start to its end or now-known
    /// last entry; none when the record has no times.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
}

/// The loop pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopPane {
    pub header: PaneHeader,
    /// The revision of the plan the pane shows.
    pub revision: u64,
    /// Who made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ChangedBy>,
    /// The saved loop the plan was written from or saved as: "Update <name>".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The plan has a source and is not the revision of it (SAV-1, computed).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub differs_from_source: bool,
    pub rows: Vec<PaneRow>,
    pub fields: Vec<PaneField>,
    /// The header's menu: save, close, stop the run.
    pub menu: Vec<Availability>,
}

/// The pane for the conversation's loop; none when it has no plan.
#[must_use]
pub fn loop_pane(snapshot: &Snapshot, caps: Capabilities) -> Option<LoopPane> {
    let Some(plan) = snapshot.plan.as_ref() else {
        return snapshot.loading.then(header::loading_pane);
    };
    let outline = plan.outline.clone().unwrap_or_default();
    let name = if outline.name.is_empty() {
        plan.loop_id.clone()
    } else {
        outline.name.clone()
    };
    // The run that stands for the loop: the latest one, unless the plan was
    // changed after it ended (then the loop is Ready again).
    let run = snapshot
        .runs
        .last()
        .filter(|r| r.lifecycle != Lifecycle::Ended || snapshot.runs.len() > plan.runs_at_accept);
    let ctx = Ctx {
        snapshot,
        run,
        outline_steps: &outline.steps,
        outline_fields: &outline.fields,
    };
    let stale = ctx.stale_steps();
    let rows: Vec<PaneRow> = outline
        .steps
        .iter()
        .enumerate()
        .map(|(i, step)| ctx.row(i + 1, step, stale.contains(&step.name)))
        .collect();
    let blocked_at = rows.iter().position(|r| r.state == RowState::Blocked);
    let state = match run {
        None => LoopState::Ready,
        Some(r) => match (r.lifecycle, r.conclusion) {
            (Lifecycle::Running, _) if blocked_at.is_some() => LoopState::Blocked,
            (Lifecycle::Running, _) => LoopState::Running,
            (Lifecycle::Paused, _) => LoopState::Paused,
            (Lifecycle::Ended, Some(Conclusion::Completed)) => LoopState::Completed,
            (Lifecycle::Ended, _) => LoopState::Cancelled,
        },
    };
    let steps = rows.len();
    let current = match state {
        LoopState::Ready => None,
        LoopState::Completed => Some(steps),
        _ => blocked_at
            .or_else(|| {
                rows.iter().position(|r| {
                    matches!(
                        r.state,
                        RowState::Running | RowState::Checking | RowState::Repairing
                    )
                })
            })
            .or_else(|| {
                rows.iter()
                    .position(|r| matches!(r.state, RowState::Pending | RowState::WaitingForValues))
            })
            .map(|i| i + 1),
    };
    let fields = ctx.fields();
    let values_to_find = fields
        .iter()
        .filter(|f| f.required && matches!(f.state, FieldState::Waiting { .. }))
        .count();
    let building = state == LoopState::Ready && header::is_building(snapshot, plan);
    let elapsed_ms = run
        .and_then(|r| r.started_ms.zip(r.ended_ms))
        .map(|(from, to)| to.saturating_sub(from));
    let (caption, main) =
        header::caption_and_main(state, building, &rows, current, values_to_find, elapsed_ms);
    let ended = matches!(
        state,
        LoopState::Ready | LoopState::Completed | LoopState::Cancelled
    );
    let differs_from_source =
        plan.source.is_some() && plan.source_digest.as_deref() != Some(plan.digest.as_str());
    let mut menu = menu::plan_menu(plan, differs_from_source, ended);
    let mut rows = rows;
    let mut main = main;
    if !caps.steer {
        menu::without_steer(&mut rows);
    }
    if !caps.conversation_loops {
        menu::require_update(&mut main, &mut menu, &mut rows);
    }
    Some(LoopPane {
        header: PaneHeader {
            name,
            state,
            steps,
            current,
            caption,
            main,
            building,
            loading: snapshot.loading,
            elapsed_ms,
        },
        revision: plan.revision,
        by: plan.by,
        source: plan.source.clone(),
        differs_from_source,
        rows,
        fields,
        menu,
    })
}
