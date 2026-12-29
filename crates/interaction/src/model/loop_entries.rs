// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The entries that say what the conversation's loop is: the accepted
//! revision, the value a field got and a step's verdict.

use std::collections::BTreeMap;

use sven_journal::Body;
use sven_vocab::loop_plan::{ChangedBy, LoopFact, LoopOutline, OutlineStep, VerdictStatus};

use super::parts::shown;
use super::Model;
use crate::snapshot::{FillView, PlanView, StepChange, StepStatus, VerdictView};

/// Whether a journal step belongs to the authored task `task`: the engine
/// names the steps of a task `<task>__<part>`.
fn of_task(step: &str, task: &str) -> bool {
    step == task
        || step
            .strip_prefix(task)
            .is_some_and(|rest| rest.starts_with("__"))
}

impl Model {
    /// A fact of the loop told by a host in this process: the same as the
    /// journal entry it stands for, or the loop's removal.
    pub(super) fn apply_loop_fact(&mut self, fact: &LoopFact) {
        let body = match fact {
            LoopFact::Revision {
                loop_id,
                revision,
                digest,
                by,
                outline,
                bundle,
                source,
                source_digest,
            } => Body::LoopRevisionAccepted {
                loop_id: loop_id.clone(),
                revision: *revision,
                digest: digest.clone(),
                previous_digest: None,
                by: *by,
                operations: Vec::new(),
                bundle: bundle.clone().map(sven_journal::Content::text),
                outline: outline.clone(),
                source: source.clone(),
                source_digest: source_digest.clone(),
            },
            LoopFact::Filled {
                field,
                value,
                source,
                found_at,
            } => Body::LoopFilled {
                field: field.clone(),
                value: sven_journal::Content::text(value.clone()),
                source: *source,
                found_at: found_at.clone(),
                run: None,
                step: None,
            },
            LoopFact::Closed => {
                self.snapshot.plan = None;
                self.snapshot.fills.clear();
                return;
            }
        };
        self.apply_loop_entry(None, &body);
    }

    /// Applies a loop entry; `answer` is the answer the entry was written in.
    pub(super) fn apply_loop_entry(&mut self, answer: Option<&str>, body: &Body) {
        match body {
            Body::LoopRevisionAccepted {
                loop_id,
                revision,
                digest,
                by,
                outline,
                bundle,
                source,
                source_digest,
                ..
            } => {
                let held = self.snapshot.plan.take();
                self.snapshot.plan = Some(match held {
                    // The same document filed again (a save): the plan did
                    // not change, only what it is saved as.
                    Some(mut plan) if plan.digest == *digest && plan.loop_id == *loop_id => {
                        plan.revision = *revision;
                        plan.source.clone_from(source);
                        plan.source_digest.clone_from(source_digest);
                        if plan.outline.is_none() {
                            plan.outline.clone_from(outline);
                        }
                        plan
                    }
                    held => PlanView {
                        loop_id: loop_id.clone(),
                        revision: *revision,
                        digest: digest.clone(),
                        by: *by,
                        runs_at_accept: self.snapshot.runs.len(),
                        step_changes: step_changes(held.as_ref(), outline.as_ref(), *by, *revision),
                        outline: outline.clone(),
                        bundle: match bundle {
                            Some(sven_journal::Content::Inline { text }) => Some(text.clone()),
                            _ => None,
                        },
                        answer_id: answer.map(str::to_string),
                        source: source.clone(),
                        source_digest: source_digest.clone(),
                    },
                });
            }
            Body::LoopFilled {
                field,
                value,
                source,
                found_at,
                ..
            } => {
                self.snapshot.fills.insert(
                    field.clone(),
                    FillView {
                        value: shown(value),
                        kept: !matches!(value, sven_journal::Content::Inline { .. }),
                        source: *source,
                        found_at: found_at.clone(),
                    },
                );
            }
            Body::LoopVerdict {
                run,
                step,
                item,
                attempt,
                status,
                evidence,
                obstacle,
                needs,
            } => {
                let blocked = *status == VerdictStatus::Blocked;
                if let Some(s) = self.run(run).and_then(|r| {
                    r.steps.iter_mut().rev().find(|s| {
                        of_task(&s.key.step, step)
                            && &s.key.item == item
                            && s.key.attempt == *attempt
                    })
                }) {
                    s.verdict = Some(VerdictView {
                        status: *status,
                        text: if blocked { obstacle } else { evidence }.clone(),
                        needs: needs.clone(),
                    });
                    if blocked && s.status == StepStatus::Running {
                        s.status = StepStatus::Blocked;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether two steps are the same step as a person reads it: a change of
/// protection is not a change of the step.
fn same_step(a: &OutlineStep, b: &OutlineStep) -> bool {
    a.title == b.title
        && a.kind == b.kind
        && a.line == b.line
        && a.prompt == b.prompt
        && a.done == b.done
        && a.context == b.context
        && a.checks == b.checks
        && a.reads_fields == b.reads_fields
        && a.sets_fields == b.sets_fields
        && a.reads_steps == b.reads_steps
        && a.body
            .iter()
            .map(|s| &s.name)
            .eq(b.body.iter().map(|s| &s.name))
}

fn find_step<'a>(steps: &'a [OutlineStep], name: &str) -> Option<&'a OutlineStep> {
    steps.iter().find_map(|s| {
        if s.name == name {
            Some(s)
        } else {
            find_step(&s.body, name)
        }
    })
}

/// Who last changed each step: the steps `outline` adds or changes against
/// the plan it replaces belong to `by` in `revision`; the others keep their
/// earlier author. Without a known author nothing is attributed.
fn step_changes(
    held: Option<&PlanView>,
    outline: Option<&LoopOutline>,
    by: Option<ChangedBy>,
    revision: u64,
) -> BTreeMap<String, StepChange> {
    let Some(outline) = outline else {
        return BTreeMap::new();
    };
    let earlier = held.map(|p| &p.step_changes);
    let before = held.and_then(|p| p.outline.as_ref());
    let mut changes = BTreeMap::new();
    fn walk(
        steps: &[OutlineStep],
        before: Option<&LoopOutline>,
        earlier: Option<&BTreeMap<String, StepChange>>,
        by: Option<ChangedBy>,
        revision: u64,
        out: &mut BTreeMap<String, StepChange>,
    ) {
        for step in steps {
            let unchanged = before
                .and_then(|o| find_step(&o.steps, &step.name))
                .is_some_and(|old| same_step(old, step));
            let change = if unchanged {
                earlier.and_then(|e| e.get(&step.name)).copied()
            } else {
                by.filter(|by| *by != ChangedBy::Unknown)
                    .map(|by| StepChange { by, revision })
            };
            if let Some(change) = change {
                out.insert(step.name.clone(), change);
            }
            walk(&step.body, before, earlier, by, revision, out);
        }
    }
    walk(&outline.steps, before, earlier, by, revision, &mut changes);
    changes
}
