// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.

//! The entries of a run: it starts, continues and ends, its steps start and
//! their attempts end, and the harness's progress events ask for a person or
//! settle what was asked. They fold into the run views and the attention list.

use sven_journal::{AttemptOutcome, Body, RunConclusion};
use sven_vocab::harness::HarnessEvent;

use super::parts::goal_view;
use super::Model;
use crate::snapshot::{Attention, Conclusion, Lifecycle, RunView, StepKey, StepStatus, StepView};

impl Model {
    /// Folds one run entry; the entries that are not about a run change nothing.
    pub(super) fn apply_run_entry(&mut self, seq: u64, body: &Body) {
        match body {
            Body::RunStarted {
                run, plan_digest, ..
            } => {
                if let Some(r) = self.run(run) {
                    r.lifecycle = Lifecycle::Running;
                    r.conclusion = None;
                } else {
                    self.snapshot.runs.push(RunView {
                        run: run.clone(),
                        plan_digest: plan_digest.clone(),
                        lifecycle: Lifecycle::Running,
                        conclusion: None,
                        reason: None,
                        continues: None,
                        continued_by: None,
                        carried: 0,
                        started_ms: self.at_ms,
                        ended_ms: None,
                        steps: Vec::new(),
                    });
                }
            }
            Body::RunContinued {
                run,
                from_run,
                carried,
            } => {
                if let Some(r) = self.run(run) {
                    r.continues = Some(from_run.clone());
                    r.carried = carried.len();
                }
                if let Some(r) = self.run(from_run) {
                    r.continued_by = Some(run.clone());
                }
            }
            Body::StepStarted {
                run,
                step,
                primitive,
                item,
                attempt,
                ..
            } => {
                let started_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    let previous = r
                        .steps
                        .iter()
                        .filter(|s| &s.key.step == step && &s.key.item == item)
                        .map(|s| s.key.attempt)
                        .max()
                        .unwrap_or(0);
                    r.steps.push(StepView {
                        key: StepKey {
                            run: run.clone(),
                            step: step.clone(),
                            item: item.clone(),
                            attempt: attempt.unwrap_or(previous + 1),
                        },
                        primitive: primitive.clone(),
                        status: StepStatus::Running,
                        reason: None,
                        goal: None,
                        verdict: None,
                        seq,
                        started_ms,
                        duration_ms: None,
                        passed: None,
                    });
                }
            }
            Body::AttemptEnded {
                run,
                step,
                outcome,
                item,
                reason,
                duration_ms,
                ..
            } => {
                let ended_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    if let Some(s) = r.steps.iter_mut().rev().find(|s| {
                        &s.key.step == step
                            && &s.key.item == item
                            && matches!(s.status, StepStatus::Running | StepStatus::Blocked)
                    }) {
                        s.status = match outcome {
                            AttemptOutcome::Completed => StepStatus::Completed,
                            AttemptOutcome::Skipped => StepStatus::Skipped,
                            AttemptOutcome::Failed => StepStatus::Failed,
                            AttemptOutcome::Retried | AttemptOutcome::Unknown => {
                                StepStatus::Retried
                            }
                        };
                        s.reason.clone_from(reason);
                        s.duration_ms = duration_ms.or_else(|| {
                            s.started_ms
                                .zip(ended_ms)
                                .map(|(from, to)| to.saturating_sub(from))
                        });
                    }
                }
            }
            Body::RunEnded {
                run,
                conclusion,
                reason,
                ..
            } => {
                let paused =
                    *conclusion == RunConclusion::Stopped && reason.as_deref() == Some("paused");
                let ended_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    r.reason.clone_from(reason);
                    if !paused {
                        r.ended_ms = ended_ms;
                    }
                    if paused {
                        r.lifecycle = Lifecycle::Paused;
                    } else {
                        r.lifecycle = Lifecycle::Ended;
                        r.conclusion = Some(match conclusion {
                            RunConclusion::Completed => Conclusion::Completed,
                            RunConclusion::Cancelled => Conclusion::Cancelled,
                            RunConclusion::Superseded => Conclusion::Superseded,
                            RunConclusion::Stopped => Conclusion::Stopped,
                            RunConclusion::Failed | RunConclusion::Unknown => Conclusion::Failed,
                        });
                        for s in &mut r.steps {
                            if s.status == StepStatus::Running {
                                s.status = StepStatus::Failed;
                            }
                        }
                    }
                }
                if !paused {
                    self.snapshot.attention.retain(|a| match a {
                        Attention::Gate { run: r, .. } | Attention::Uncertain { run: r, .. } => {
                            r != run
                        }
                        _ => true,
                    });
                }
            }
            Body::RunProgress { run, event } => self.apply_progress(run, event),
            _ => {}
        }
    }

    fn apply_progress(&mut self, run: &str, event: &HarnessEvent) {
        match event {
            HarnessEvent::PersonAsked {
                step,
                gate,
                instructions,
                evidence,
                role,
                subject,
            } => {
                self.attend(Attention::Gate {
                    run: run.to_string(),
                    step: step.clone(),
                    gate: gate.clone(),
                    instructions: instructions.clone(),
                    evidence: evidence.clone(),
                    role: role.clone(),
                    subject: subject.clone(),
                });
            }
            HarnessEvent::PersonAnswered { gate, .. } => self.settle(&format!("gate:{run}:{gate}")),
            HarnessEvent::Uncertain { step, task } => {
                self.attend(Attention::Uncertain {
                    run: run.to_string(),
                    step: step.clone(),
                    task: task.clone(),
                });
            }
            HarnessEvent::UncertainResolved { task, .. } => {
                self.settle(&format!("uncertain:{run}:{task}"))
            }
            HarnessEvent::Goal {
                step,
                goal,
                by,
                change,
            } => {
                let met_by_person = change == "met" && by.is_some();
                let view = goal_view(goal, by.clone(), met_by_person);
                if let Some(s) = self.latest_step(run, step) {
                    s.goal = (change != "cleared").then_some(view);
                }
            }
            HarnessEvent::GateEvaluated { step, passed, .. } => {
                if let Some(s) = self.latest_step(run, step) {
                    s.passed = Some(*passed);
                }
            }
            HarnessEvent::Verified { ok, .. } => {
                // The event does not name its step: it is the latest check
                // step of the run whose verdict is not known yet.
                if let Some(s) = self.run(run).and_then(|r| {
                    r.steps
                        .iter_mut()
                        .rev()
                        .find(|s| s.passed.is_none() && crate::pane::is_check_step(&s.key.step))
                }) {
                    s.passed = Some(*ok);
                }
            }
            _ => {}
        }
    }
}
