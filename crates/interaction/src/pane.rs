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
use sven_vocab::loop_plan::{OutlineField, OutlineStep, StepKind, ValueSource};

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
    Blocked,
    Completed,
    Failed,
    Skipped,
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
    pub state: RowState,
    /// The latest attempt, from 1; 0 before the first.
    pub attempt: u64,
    /// Completed, but a step it takes its input from ran again since.
    pub stale: bool,
    pub protected: bool,
    /// The step's own verdict, once it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<VerdictView>,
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
}

/// The loop pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopPane {
    pub header: PaneHeader,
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
    let plan = snapshot.plan.as_ref()?;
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
                rows.iter()
                    .position(|r| matches!(r.state, RowState::Running))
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
    let (caption, main) = match state {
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
            format!("Done · {steps} {}", plural(steps, "step", "steps")),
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
    let mut menu = vec![
        availability(Action::Save, true, ""),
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
        },
        rows,
        fields,
        menu,
    })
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
                let older = depends_on(step).into_iter().any(|dep| {
                    self.last_run_of(dep).is_some_and(|at| at > own)
                        || stale.iter().any(|s| s == dep)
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
        PaneRow {
            number,
            name: step.name.clone(),
            title: step.title.clone(),
            kind: step.kind,
            line: step.line.clone(),
            attempt: own.iter().map(|(_, s)| s.key.attempt).max().unwrap_or(0),
            stale,
            protected: step.protected,
            verdict: latest.and_then(|s| s.verdict.clone()),
            actions: row_actions(state, stale),
            state,
            body,
            items,
            counts,
        }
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
            attempt: views.iter().map(|s| s.key.attempt).max().unwrap_or(0),
            stale: false,
            protected: step.protected,
            verdict: None,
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
        RowState::Running => vec![yes(Action::Steer)],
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
