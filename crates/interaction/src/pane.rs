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

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sven_vocab::loop_plan::{
    ChangedBy, MessageOrigin, OutlineField, OutlineStep, PromptKind, StepKind, ValueSource,
};

use crate::actions::{Action, Availability, Capabilities};
use crate::snapshot::{
    Conclusion, Lifecycle, RunView, Snapshot, StepStatus, StepView, VerdictView,
};

const UPDATE_SVEN: &str = "Update sven on this computer to run loops here.";
/// Items listed in a for-each row before the rest is counted (PAN-11).
pub const ITEMS_LISTED: usize = 20;
const ITEM_CONTEXT: usize = 5;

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

fn control(action: Action, label: &str, ok: bool, reason: &str) -> Control {
    Control {
        action,
        label: label.to_string(),
        available: ok,
        reason: (!ok).then(|| reason.to_string()),
    }
}

fn availability(action: Action, ok: bool, reason: &str) -> Availability {
    Availability {
        action,
        available: ok,
        reason: (!ok).then(|| reason.to_string()),
    }
}

/// The pane for the conversation's loop; none when it has no plan.
#[must_use]
pub fn loop_pane(snapshot: &Snapshot, caps: Capabilities) -> Option<LoopPane> {
    let Some(plan) = snapshot.plan.as_ref() else {
        return snapshot.loading.then(loading_pane);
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
    let at = current.unwrap_or(steps);
    let building = state == LoopState::Ready && is_building(snapshot, plan);
    let elapsed_ms = run.and_then(|r| r.started_ms.zip(r.ended_ms)).map(|(from, to)| to.saturating_sub(from));
    let (caption, main) = match state {
        LoopState::Ready if building => (
            "sven is writing the plan".to_string(),
            control(Action::Start, "Play", steps > 0, "The plan has no steps"),
        ),
        LoopState::Ready => (
            format!(
                "{steps} {} · {values_to_find} {} to find",
                plural(steps, "step", "steps"),
                plural(values_to_find, "value", "values")
            ),
            control(Action::Start, "Play", steps > 0, "The plan has no steps"),
        ),
        LoopState::Running => (
            current
                .and_then(|n| rows.get(n - 1))
                .map(|r| r.title.clone())
                .unwrap_or_default(),
            control(Action::Pause, "Pause", true, ""),
        ),
        LoopState::Paused => (
            format!("Paused at step {at}"),
            control(Action::Resume, "Play", true, ""),
        ),
        LoopState::Blocked => (
            "Needs you".to_string(),
            control(
                Action::Resume,
                "Play",
                false,
                &format!("Choose what to do at step {at}"),
            ),
        ),
        LoopState::Completed => (
            match elapsed_ms.filter(|ms| *ms >= 1000) {
                Some(ms) => format!(
                    "Done · {steps} {} · {}",
                    plural(steps, "step", "steps"),
                    duration_words(ms)
                ),
                None => format!("Done · {steps} {}", plural(steps, "step", "steps")),
            },
            control(Action::Start, "Run again", true, ""),
        ),
        LoopState::Cancelled => (
            format!("Stopped at step {at}"),
            control(Action::Start, "Run again", true, ""),
        ),
    };
    let ended = matches!(
        state,
        LoopState::Ready | LoopState::Completed | LoopState::Cancelled
    );
    let differs_from_source =
        plan.source.is_some() && plan.source_digest.as_deref() != Some(plan.digest.as_str());
    // SAV-1: "Save as loop" without a source; "Update" and "Save as a new
    // loop" when the plan has one and differs from it.
    let mut menu = vec![
        availability(
            Action::Save,
            plan.source.is_none() || differs_from_source,
            "The plan is the saved loop",
        ),
        availability(
            Action::SaveNew,
            plan.source.is_some() && differs_from_source,
            "The plan has no saved loop to differ from",
        ),
        availability(Action::Cancel, !ended, "No run is active"),
        availability(Action::Close, ended, "A run has not ended"),
    ];
    let mut rows = rows;
    let mut main = main;
    if !caps.conversation_loops {
        main.available = false;
        main.reason = Some(UPDATE_SVEN.to_string());
        for item in &mut menu {
            item.available = false;
            item.reason = Some(UPDATE_SVEN.to_string());
        }
        for row in &mut rows {
            for a in &mut row.actions {
                a.available = false;
                a.reason = Some(UPDATE_SVEN.to_string());
            }
        }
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

/// The pane of a conversation whose journal is still being read: a surface
/// that knows the conversation holds a loop sets [`Snapshot::loading`].
fn loading_pane() -> LoopPane {
    LoopPane {
        header: PaneHeader {
            name: String::new(),
            state: LoopState::Ready,
            steps: 0,
            current: None,
            caption: "Loading the plan".to_string(),
            main: control(Action::Start, "Play", false, "Loading the plan"),
            building: false,
            loading: true,
            elapsed_ms: None,
        },
        revision: 0,
        by: None,
        source: None,
        differs_from_source: false,
        rows: Vec::new(),
        fields: Vec::new(),
        menu: Vec::new(),
    }
}

/// Whether the model is writing the plan in the answer in flight: the
/// revision came from the model, in the answer that is still being written.
fn is_building(snapshot: &Snapshot, plan: &crate::snapshot::PlanView) -> bool {
    snapshot.activity.working
        && matches!(
            plan.by,
            Some(ChangedBy::ModelInPersonTurn | ChangedBy::ModelInLoopTurn)
        )
        && plan.answer_id == snapshot.activity.answer_id
}

/// A time in words, from whole seconds up: "45 s", "14 min", "2 h 5 min".
fn duration_words(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min", seconds / 60),
        _ => match (seconds / 3600, seconds % 3600 / 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
    }
}

/// Whether a journal step is a check of a task: the engine names the steps
/// of a check `<task>__v<index>_<kind>_a<attempt>`.
#[must_use]
pub(crate) fn is_check_step(step: &str) -> bool {
    check_index(step).is_some()
}

/// The index of the check a journal step belongs to.
fn check_index(step: &str) -> Option<usize> {
    let part = step.split_once("__")?.1;
    let digits = part.strip_prefix('v')?;
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    if end == 0 || !digits[end..].starts_with('_') {
        return None;
    }
    digits[..end].parse().ok()
}

/// Whether a journal step is the work of a task: the task's own step or its
/// `work` part, not a check, a skip or a rollback.
fn is_work_step(step: &str, task: &str) -> bool {
    step == task
        || step
            .strip_prefix(task)
            .is_some_and(|rest| rest == "__work")
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// Room for the steps of one run when positions order steps across runs.
const POSITIONS_PER_RUN: usize = 1 << 20;

struct Ctx<'a> {
    snapshot: &'a Snapshot,
    run: Option<&'a RunView>,
    outline_steps: &'a [OutlineStep],
    outline_fields: &'a [OutlineField],
}

impl<'a> Ctx<'a> {
    /// The run and the runs it continued, oldest first: a step a continuation
    /// carried completed in one of the earlier ones.
    fn chain(&self) -> Vec<&'a RunView> {
        let mut chain: Vec<&RunView> = Vec::new();
        let mut at = self.run;
        while let Some(run) = at {
            if chain.iter().any(|seen| seen.run == run.run) {
                break;
            }
            chain.push(run);
            at = run
                .continues
                .as_deref()
                .and_then(|from| self.snapshot.runs.iter().find(|r| r.run == from));
        }
        chain.reverse();
        chain
    }

    /// The authored task a journal step belongs to. The engine names the steps
    /// of a task `<task>__<part>` (`one__work`); a step named as the task is
    /// the task's own.
    fn task_of<'s>(&self, step: &'s str) -> &'s str {
        let named = |name: &str| {
            self.outline_steps
                .iter()
                .chain(self.outline_steps.iter().flat_map(|s| s.body.iter()))
                .any(|s| s.name == name)
        };
        if named(step) {
            return step;
        }
        step.split_once("__")
            .map(|(task, _)| task)
            .filter(|task| named(task))
            .unwrap_or(step)
    }

    /// The executions of a task in the run and the runs it continued, in the
    /// order they started, as (position, execution). A position orders them
    /// across runs.
    fn executions<'s>(&'s self, name: &'s str) -> impl Iterator<Item = (usize, &'s StepView)> + 's {
        self.chain()
            .into_iter()
            .enumerate()
            .flat_map(|(run, r)| {
                r.steps
                    .iter()
                    .enumerate()
                    .map(move |(at, s)| (run * POSITIONS_PER_RUN + at, s))
            })
            .filter(move |(_, s)| self.task_of(&s.key.step) == name)
    }

    fn has_value(&self, field: &OutlineField) -> bool {
        self.snapshot.fills.contains_key(&field.name) || field.default.is_some()
    }

    fn state_of(&self, executions: &[&StepView], step: &OutlineStep) -> RowState {
        match executions.last() {
            Some(s) => match s.status {
                StepStatus::Running => RowState::Running,
                StepStatus::Blocked => RowState::Blocked,
                StepStatus::Completed => RowState::Completed,
                StepStatus::Skipped => RowState::Skipped,
                StepStatus::Failed => RowState::Failed,
                StepStatus::Retried => RowState::Pending,
            },
            None => {
                let waits = step.reads_fields.iter().any(|f| {
                    self.outline_fields
                        .iter()
                        .find(|o| &o.name == f)
                        .is_some_and(|o| o.required && !self.has_value(o))
                });
                if waits {
                    RowState::WaitingForValues
                } else {
                    RowState::Pending
                }
            }
        }
    }

    /// The latest position in the run at which the step ran: for a
    /// for-each, the latest of its body's steps.
    fn last_run_of(&self, name: &str) -> Option<usize> {
        let names: Vec<&str> = match self.outline_steps.iter().find(|s| s.name == name) {
            Some(s) if s.kind == StepKind::ForEach => {
                s.body.iter().map(|b| b.name.as_str()).collect()
            }
            _ => vec![name],
        };
        names
            .into_iter()
            .flat_map(|n| self.executions(n).map(|(i, _)| i))
            .max()
    }

    /// The journal entry at which the step, or for a for-each its body, last
    /// started.
    fn last_start_of(&self, name: &str) -> Option<u64> {
        let names: Vec<&str> = match self.outline_steps.iter().find(|s| s.name == name) {
            Some(s) if s.kind == StepKind::ForEach => {
                s.body.iter().map(|b| b.name.as_str()).collect()
            }
            _ => vec![name],
        };
        names
            .into_iter()
            .flat_map(|n| self.executions(n).map(|(_, s)| s.seq))
            .max()
    }

    /// The steps that are Completed and stale (RER-2): a step they read from
    /// ran again since they completed, or is itself stale. Only a mark; the
    /// machine does not run them by itself.
    fn stale_steps(&self) -> Vec<String> {
        let depends_on = |step: &'a OutlineStep| -> Vec<&'a str> {
            let mut deps: Vec<&str> = step.reads_steps.iter().map(String::as_str).collect();
            for field in &step.reads_fields {
                deps.extend(
                    self.outline_steps
                        .iter()
                        .filter(|s| s.name != step.name && s.sets_fields.contains(field))
                        .map(|s| s.name.as_str()),
                );
            }
            deps
        };
        let completed = |step: &OutlineStep| {
            let own: Vec<&StepView> = self
                .executions(&step.name)
                .filter(|(_, s)| s.key.item.is_none())
                .map(|(_, s)| s)
                .collect();
            match step.kind {
                StepKind::ForEach => self.last_run_of(&step.name).is_some(),
                _ => own
                    .last()
                    .is_some_and(|s| s.status == StepStatus::Completed),
            }
        };
        let mut stale: Vec<String> = Vec::new();
        loop {
            let before = stale.len();
            for step in self.outline_steps {
                if stale.contains(&step.name) || !completed(step) {
                    continue;
                }
                let Some(own) = self.last_run_of(&step.name) else {
                    continue;
                };
                // A mark the person left stays away until a step this one
                // reads ran after that (RER-2 "Leave it").
                let kept = self.snapshot.kept_stale.get(&step.name).copied();
                let older = depends_on(step).into_iter().any(|dep| {
                    let reran = self.last_run_of(dep).is_some_and(|at| at > own)
                        && kept.map_or(true, |kept| {
                            self.last_start_of(dep).is_some_and(|seq| seq > kept)
                        });
                    reran || stale.iter().any(|s| s == dep)
                });
                if older {
                    stale.push(step.name.clone());
                }
            }
            if stale.len() == before {
                return stale;
            }
        }
    }

    fn row(&self, number: usize, step: &OutlineStep, marked_stale: bool) -> PaneRow {
        let own: Vec<(usize, &StepView)> = self
            .executions(&step.name)
            .filter(|(_, s)| s.key.item.is_none())
            .collect();
        let views: Vec<&StepView> = own.iter().map(|(_, s)| *s).collect();
        let mut state = self.state_of(&views, step);
        if state == RowState::Running {
            state = self.phase(&step.name, &views);
        }
        let body: Vec<PaneRow> = step
            .body
            .iter()
            .enumerate()
            .map(|(i, b)| self.body_row(i + 1, b))
            .collect();
        let (items, counts) = if step.kind == StepKind::ForEach {
            let (items, counts) = self.items(step);
            if counts.total > 0 && own.is_empty() {
                state = if counts.blocked > 0 {
                    RowState::Blocked
                } else if counts.running > 0 || counts.done > 0 {
                    RowState::Running
                } else {
                    state
                };
                if counts.done + counts.failed == counts.total && counts.running == 0 {
                    state = RowState::Completed;
                }
            }
            (items, Some(counts))
        } else {
            (Vec::new(), None)
        };
        let latest = own.last().map(|(_, s)| *s);
        let stale = state == RowState::Completed && marked_stale;
        let checks = self.checks(step, &views);
        let change = self
            .snapshot
            .plan
            .as_ref()
            .and_then(|p| p.step_changes.get(&step.name));
        PaneRow {
            number,
            name: step.name.clone(),
            title: step.title.clone(),
            kind: step.kind,
            line: step.line.clone(),
            prompt: step.prompt.clone(),
            done: step.done.clone(),
            attempt: own.iter().map(|(_, s)| s.key.attempt).max().unwrap_or(0),
            stale,
            protected: step.protected,
            verdict: latest.and_then(|s| s.verdict.clone()),
            not_checked: state == RowState::Completed
                && step.kind != StepKind::Command
                && step.checks.is_empty(),
            attempts: self.attempts(&step.name, &own),
            duration_ms: self.time_of(step),
            changed_by: change.map(|c| c.by),
            changed_in: change.map(|c| c.revision),
            checks,
            actions: row_actions(state, stale),
            state,
            body,
            items,
            counts,
        }
    }

    /// The state of a step that runs now (8.3): Checking while its checks
    /// run or the model was asked to confirm, Repairing while the model fixes
    /// what a check found, else Running.
    fn phase(&self, task: &str, views: &[&StepView]) -> RowState {
        if views
            .last()
            .is_some_and(|s| s.status == StepStatus::Running && is_check_step(&s.key.step))
        {
            return RowState::Checking;
        }
        let run = self.run.map(|r| r.run.as_str());
        let prompt = self.snapshot.messages.iter().rev().find_map(|m| match &m.origin {
            Some(MessageOrigin::Loop {
                run: from,
                step,
                prompt,
                ..
            }) if Some(from.as_str()) == run && step == task => Some(*prompt),
            _ => None,
        });
        match prompt {
            Some(PromptKind::Confirm) => RowState::Checking,
            Some(PromptKind::Repair) => RowState::Repairing,
            _ => RowState::Running,
        }
    }

    /// The checks of a step with the verdict of the latest execution of
    /// each: the engine numbers them in the order the step lists them.
    fn checks(&self, step: &OutlineStep, views: &[&StepView]) -> Vec<CheckRow> {
        step.checks
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let latest = views
                    .iter()
                    .rev()
                    .find(|s| check_index(&s.key.step) == Some(i));
                let verdict = match latest {
                    None => CheckVerdict::Pending,
                    Some(s) => match (s.passed, s.status) {
                        (Some(true), _) => CheckVerdict::Passed,
                        (Some(false), _) => CheckVerdict::Failed,
                        (None, StepStatus::Running) => CheckVerdict::Running,
                        (None, StepStatus::Failed) => CheckVerdict::Failed,
                        (None, _) => CheckVerdict::Pending,
                    },
                };
                CheckRow {
                    name: name.clone(),
                    verdict,
                }
            })
            .collect()
    }

    /// Every attempt of a step's own work, oldest first.
    fn attempts(&self, task: &str, own: &[(usize, &StepView)]) -> Vec<AttemptRow> {
        own.iter()
            .map(|(_, s)| *s)
            .filter(|s| is_work_step(&s.key.step, task))
            .map(|s| AttemptRow {
                attempt: s.key.attempt,
                outcome: s.status,
                duration_ms: s.duration_ms,
                reason: s.reason.clone(),
                verdict: s.verdict.clone(),
                thread: self
                    .snapshot
                    .threads
                    .iter()
                    .find(|t| {
                        t.run.as_deref() == Some(s.key.run.as_str())
                            && t.item == s.key.item
                            && t.attempt == Some(s.key.attempt)
                            && t.step.as_deref().is_some_and(|n| self.task_of(n) == task)
                    })
                    .map(|t| t.thread.clone()),
            })
            .collect()
    }

    /// The time a step took: every execution of it, and for a for-each of
    /// its body's steps, added up. None when the record has no times.
    fn time_of(&self, step: &OutlineStep) -> Option<u64> {
        let names: Vec<&str> = if step.kind == StepKind::ForEach {
            step.body.iter().map(|b| b.name.as_str()).collect()
        } else {
            vec![step.name.as_str()]
        };
        names
            .into_iter()
            .flat_map(|n| self.executions(n))
            .filter_map(|(_, s)| s.duration_ms)
            .reduce(|a, b| a + b)
    }

    /// A row of a for-each's body, once: the shape of an item, in the state
    /// of the item that runs now, or else pending.
    fn body_row(&self, number: usize, step: &OutlineStep) -> PaneRow {
        let views: Vec<&StepView> = self.executions(&step.name).map(|(_, s)| s).collect();
        let state = self.state_of(&views, step);
        PaneRow {
            number,
            name: step.name.clone(),
            title: step.title.clone(),
            kind: step.kind,
            line: step.line.clone(),
            prompt: step.prompt.clone(),
            done: step.done.clone(),
            attempt: views.iter().map(|s| s.key.attempt).max().unwrap_or(0),
            stale: false,
            protected: step.protected,
            verdict: None,
            not_checked: false,
            checks: Vec::new(),
            attempts: Vec::new(),
            duration_ms: None,
            changed_by: self
                .snapshot
                .plan
                .as_ref()
                .and_then(|p| p.step_changes.get(&step.name))
                .map(|c| c.by),
            changed_in: self
                .snapshot
                .plan
                .as_ref()
                .and_then(|p| p.step_changes.get(&step.name))
                .map(|c| c.revision),
            body: Vec::new(),
            items: Vec::new(),
            counts: None,
            actions: Vec::new(),
            state,
        }
    }

    /// The items of a for-each and what they count, by the executions of the
    /// steps of its body.
    fn items(&self, step: &OutlineStep) -> (Vec<ItemRow>, ItemCounts) {
        let mut seen: BTreeMap<&str, Vec<&StepView>> = BTreeMap::new();
        let mut order: Vec<&str> = Vec::new();
        for body in &step.body {
            for (_, s) in self.executions(&body.name) {
                if let Some(id) = s.key.item.as_deref() {
                    if !seen.contains_key(id) {
                        order.push(id);
                    }
                    seen.entry(id).or_default().push(s);
                }
            }
        }
        let width = step.body.len().max(1);
        let state_of = |id: &str| -> RowState {
            let all = &seen[id];
            let latest = |name: &str| {
                all.iter()
                    .rev()
                    .find(|s| self.task_of(&s.key.step) == name)
                    .map(|s| s.status)
            };
            let statuses: Vec<Option<StepStatus>> =
                step.body.iter().map(|b| latest(&b.name)).collect();
            if statuses.contains(&Some(StepStatus::Blocked)) {
                RowState::Blocked
            } else if statuses.contains(&Some(StepStatus::Failed)) {
                RowState::Failed
            } else if statuses.contains(&Some(StepStatus::Running)) {
                RowState::Running
            } else if statuses
                .iter()
                .filter(|s| matches!(s, Some(StepStatus::Completed | StepStatus::Skipped)))
                .count()
                == width
            {
                RowState::Completed
            } else {
                RowState::Running
            }
        };
        let rows: Vec<ItemRow> = order
            .iter()
            .map(|id| ItemRow {
                id: (*id).to_string(),
                state: state_of(id),
            })
            .collect();
        let known = self
            .snapshot
            .fills
            .get(&step.line)
            .and_then(|f| serde_json::from_str::<Vec<serde_json::Value>>(&f.value).ok())
            .map(|v| v.len());
        let count = |s: RowState| rows.iter().filter(|r| r.state == s).count();
        let counts = ItemCounts {
            total: known.unwrap_or(rows.len()).max(rows.len()),
            done: count(RowState::Completed),
            running: count(RowState::Running),
            blocked: count(RowState::Blocked),
            failed: count(RowState::Failed),
        };
        (listed(rows), counts)
    }

    fn fields(&self) -> Vec<PaneField> {
        self.outline_fields
            .iter()
            .map(|f| {
                let state = match self.snapshot.fills.get(&f.name) {
                    Some(fill) => FieldState::Filled {
                        value: fill.value.clone(),
                        source: fill.source,
                        found_at: fill.found_at.clone(),
                    },
                    None => match &f.default {
                        Some(d) => FieldState::Filled {
                            value: d.clone(),
                            source: ValueSource::Default,
                            found_at: None,
                        },
                        None => FieldState::Waiting {
                            who: self.who_fills(&f.name),
                        },
                    },
                };
                let started = self.outline_steps.iter().any(|s| {
                    // A step that gives the field its value may run: it is the
                    // one that is filling it.
                    s.reads_fields.contains(&f.name)
                        && !s.sets_fields.contains(&f.name)
                        && self.executions(&s.name).next().is_some()
                });
                PaneField {
                    name: f.name.clone(),
                    description: f.description.clone(),
                    required: f.required,
                    state,
                    can_change: !started,
                    frozen_by: self
                        .outline_steps
                        .iter()
                        .find(|s| {
                            s.kind == StepKind::ForEach
                                && s.reads_fields.contains(&f.name)
                                && self.last_run_of(&s.name).is_some()
                        })
                        .map(|s| s.name.clone()),
                }
            })
            .collect()
    }

    /// "sven finds this in step 1", or who gives an input before the start.
    fn who_fills(&self, field: &str) -> String {
        match self
            .outline_steps
            .iter()
            .position(|s| s.sets_fields.iter().any(|f| f == field))
        {
            Some(i) => format!("sven finds this in step {}", i + 1),
            None => "sven finds this when the loop starts".to_string(),
        }
    }
}

/// The actions of a row, shown only when available (PAN-13).
fn row_actions(state: RowState, stale: bool) -> Vec<Availability> {
    let yes = |a| availability(a, true, "");
    match state {
        RowState::Pending | RowState::WaitingForValues => vec![yes(Action::ChangePlan)],
        // A check is a command: only a model's turn has something to stop.
        RowState::Checking => vec![yes(Action::Steer)],
        RowState::Running | RowState::Repairing => vec![yes(Action::Steer), yes(Action::StopStep)],
        RowState::Blocked => vec![
            yes(Action::Retry),
            yes(Action::ResolveDone),
            yes(Action::ResolveSkip),
        ],
        RowState::Completed | RowState::Skipped if stale => {
            vec![yes(Action::Rerun), yes(Action::KeepStale)]
        }
        RowState::Completed | RowState::Skipped => vec![yes(Action::Rerun)],
        RowState::Failed => vec![yes(Action::Retry)],
    }
}

/// A long list shows the items that run, are blocked or failed, and the five
/// before and after the current one (PAN-11); the counts say the rest.
fn listed(rows: Vec<ItemRow>) -> Vec<ItemRow> {
    if rows.len() <= ITEMS_LISTED {
        return rows;
    }
    let current = rows
        .iter()
        .rposition(|r| r.state == RowState::Running)
        .or_else(|| rows.iter().rposition(|r| r.state == RowState::Completed))
        .unwrap_or(0);
    rows.into_iter()
        .enumerate()
        .filter(|(i, r)| {
            matches!(
                r.state,
                RowState::Running | RowState::Blocked | RowState::Failed
            ) || i.abs_diff(current) <= ITEM_CONTEXT
        })
        .map(|(_, r)| r)
        .collect()
}
