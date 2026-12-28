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

use sven_journal::Body;
use sven_vocab::loop_plan::VerdictStatus;

use super::parts::shown;
use super::Model;
use crate::snapshot::{FillView, PlanView, StepStatus, VerdictView};

/// Whether a journal step belongs to the authored task `task`: the engine
/// names the steps of a task `<task>__<part>`.
fn of_task(step: &str, task: &str) -> bool {
    step == task
        || step
            .strip_prefix(task)
            .is_some_and(|rest| rest.starts_with("__"))
}

impl Model {
    pub(super) fn apply_loop_entry(&mut self, body: &Body) {
        match body {
            Body::LoopRevisionAccepted {
                loop_id,
                revision,
                digest,
                by,
                outline,
                bundle,
                ..
            } => {
                self.snapshot.plan = Some(PlanView {
                    loop_id: loop_id.clone(),
                    revision: *revision,
                    digest: digest.clone(),
                    by: *by,
                    runs_at_accept: self.snapshot.runs.len(),
                    outline: outline.clone(),
                    bundle: match bundle {
                        Some(sven_journal::Content::Inline { text }) => Some(text.clone()),
                        _ => None,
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
