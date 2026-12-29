// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The rows of the pane: what became of each step, its checks, attempts
//! and items, derived from the journal's step executions.

use std::collections::BTreeMap;

use sven_vocab::loop_plan::{MessageOrigin, OutlineField, OutlineStep, PromptKind, StepKind};

use super::menu::row_actions;
use super::{
    AttemptRow, CheckRow, CheckVerdict, ItemCounts, ItemRow, PaneRow, RowState, ITEMS_LISTED,
};
use crate::snapshot::{RunView, Snapshot, StepStatus, StepView};

const ITEM_CONTEXT: usize = 5;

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
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    if end == 0 || !digits[end..].starts_with('_') {
        return None;
    }
    digits[..end].parse().ok()
}

/// Whether a journal step is the work of a task: the task's own step or its
/// `work` part, not a check, a skip or a rollback.
fn is_work_step(step: &str, task: &str) -> bool {
    step == task || step.strip_prefix(task).is_some_and(|rest| rest == "__work")
}

/// Room for the steps of one run when positions order steps across runs.
const POSITIONS_PER_RUN: usize = 1 << 20;

pub(super) struct Ctx<'a> {
    pub(super) snapshot: &'a Snapshot,
    pub(super) run: Option<&'a RunView>,
    pub(super) outline_steps: &'a [OutlineStep],
    pub(super) outline_fields: &'a [OutlineField],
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
    pub(super) fn executions<'s>(
        &'s self,
        name: &'s str,
    ) -> impl Iterator<Item = (usize, &'s StepView)> + 's {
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
    pub(super) fn last_run_of(&self, name: &str) -> Option<usize> {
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
    pub(super) fn stale_steps(&self) -> Vec<String> {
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
                        && kept.is_none_or(|kept| {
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

    pub(super) fn row(&self, number: usize, step: &OutlineStep, marked_stale: bool) -> PaneRow {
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
        let prompt = self
            .snapshot
            .messages
            .iter()
            .rev()
            .find_map(|m| match &m.origin {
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
