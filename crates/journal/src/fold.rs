// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The journal derived from the session event stream: a pure fold from
//! [`SessionEvent`] to entry [`Body`]s, so the one event type stays the one
//! source and the journal is never a second vocabulary written beside it.
//!
//! Only completed parts become entries (JNL-7): a reply as it was filed, a
//! finished call, an answered question. Deltas, progress, usage counters,
//! waiting notices and the kernel's transition trace are live stream only.
//! The fold keeps the little state it needs to classify (what the model was
//! shown of a call until the call finishes, the goal as it last stood).

use std::collections::HashMap;

use sven_vocab::goal::{Goal, GoalStatus};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::{NoticeFrom, SessionEvent};

use crate::body::{
    AttemptOutcome, Body, Content, ContextCause, DiagnosticKind, Environment, Role, RunConclusion,
};

/// The fold's state between events.
#[derive(Debug, Default)]
pub struct EventFold {
    /// What the model was shown of a call, by call id, until it finishes.
    shown: HashMap<String, String>,
    /// The goal as the last update left it.
    goal: Option<Goal>,
    /// Where this writer's steps run, recorded on every step it starts.
    environment: Option<Environment>,
}

impl EventFold {
    /// A fold that records `environment` on every step execution it starts
    /// (RUN-8).
    #[must_use]
    pub fn in_environment(environment: Environment) -> Self {
        Self {
            environment: Some(environment),
            ..Self::default()
        }
    }

    /// Whether `event` is live stream only and never adds an entry (JNL-7):
    /// a delta, progress, a usage counter, a waiting notice, the kernel's
    /// transition trace.
    #[must_use]
    pub fn is_live_only(event: &SessionEvent) -> bool {
        matches!(
            event,
            SessionEvent::TextDelta(_)
                | SessionEvent::ThinkingDelta(_)
                | SessionEvent::TextComplete(_)
                | SessionEvent::ThinkingComplete(_)
                | SessionEvent::ToolCallStarted(_)
                | SessionEvent::ToolProgress { .. }
                | SessionEvent::TokenUsage { .. }
                | SessionEvent::ResponseSampled(_)
                | SessionEvent::ModelWaiting { .. }
                | SessionEvent::ContextBudget(_)
                | SessionEvent::Transition { .. }
                | SessionEvent::TurnComplete
        )
    }

    /// The entries `event` adds to the journal, in order; none for a live
    /// stream event.
    pub fn observe(&mut self, event: &SessionEvent) -> Vec<Body> {
        match event {
            SessionEvent::UserMessage(text) | SessionEvent::Steered { text } => {
                vec![Body::message(Role::User, text.clone())]
            }
            SessionEvent::NoteFiled(text) => vec![Body::message(Role::Note, text.clone())],
            SessionEvent::Notice(notice) => {
                let role = match notice.from {
                    NoticeFrom::Peer => Role::Peer,
                    NoticeFrom::System => Role::Host,
                };
                vec![Body::message(role, notice.text.clone())]
            }
            SessionEvent::ReplyFiled(reply) => {
                let mut bodies = Vec::with_capacity(reply.calls.len() + 1);
                if !reply.text.is_empty() || !reply.reasoning.is_empty() {
                    bodies.push(Body::Message {
                        role: Role::Assistant,
                        content: Content::text(reply.text.clone()),
                        reasoning: (!reply.reasoning.is_empty())
                            .then(|| Content::text(reply.reasoning.clone())),
                        attachments: Vec::new(),
                    });
                }
                bodies.extend(reply.calls.iter().map(|call| Body::ToolCall {
                    call_id: call.id.clone(),
                    tool: call.name.clone(),
                    arguments: Content::text(call.arguments.clone()),
                }));
                bodies
            }
            SessionEvent::ResultShown { call_id, shown, .. } => {
                self.shown.insert(call_id.clone(), shown.clone());
                Vec::new()
            }
            SessionEvent::ToolCallFinished {
                call_id,
                tool_name,
                output,
                is_error,
                artifacts,
                ..
            } => {
                let shown = self
                    .shown
                    .remove(call_id)
                    .filter(|shown| shown != output)
                    .map(Content::text);
                vec![Body::ToolResult {
                    call_id: call_id.clone(),
                    tool: tool_name.clone(),
                    is_error: *is_error,
                    output: Content::text(output.clone()),
                    shown,
                    artifacts: artifacts.iter().map(|a| a.uri.clone()).collect(),
                }]
            }
            SessionEvent::Question {
                id,
                questions,
                link,
            } => vec![Body::QuestionAsked {
                id: id.clone(),
                questions: questions.clone(),
                link: link.as_ref().map(|l| l.url.clone()),
            }],
            SessionEvent::QuestionAnswer { id, answer } => vec![Body::QuestionAnswered {
                id: id.clone(),
                answer: Content::text(answer.clone()),
            }],
            SessionEvent::GoalUpdated(update) => self.goal(update.goal.clone(), &update.note),
            SessionEvent::ContextCompacted {
                tokens_before,
                tokens_after,
                strategy,
                summary,
                ..
            } => vec![Body::ContextTransition {
                segment: None,
                cause: ContextCause::Compaction {
                    strategy: strategy.clone(),
                    tokens_before: *tokens_before,
                    tokens_after: *tokens_after,
                },
                summary: summary.clone().map(Content::text),
                refs: Vec::new(),
            }],
            SessionEvent::ContextRewritten { segment, cause, .. } => {
                vec![Body::ContextTransition {
                    segment: Some(*segment),
                    cause: ContextCause::Rewrite { rewrite: *cause },
                    summary: None,
                    refs: Vec::new(),
                }]
            }
            SessionEvent::Error(message) => vec![Body::DiagnosticFlag {
                flag: DiagnosticKind::Error,
                detail: message.clone(),
                refs: Vec::new(),
            }],
            SessionEvent::EventsDropped { count } => vec![Body::DiagnosticFlag {
                flag: DiagnosticKind::EventsDropped,
                detail: format!("{count} event(s) were lost before they were journaled"),
                refs: Vec::new(),
            }],
            SessionEvent::Harness { run_id, event } => self.harness(run_id, event),
            _ => Vec::new(),
        }
    }

    /// Classifies a goal update against the goal as it last stood.
    fn goal(&mut self, goal: Option<Goal>, note: &str) -> Vec<Body> {
        let previous = std::mem::replace(&mut self.goal, goal.clone());
        let note = note.to_string();
        let body = match (previous, goal) {
            (None, None) => return Vec::new(),
            (Some(previous), None) => Body::GoalCleared {
                goal_id: Some(previous.id),
                note,
            },
            (previous, Some(goal)) => {
                let same = previous.as_ref().is_some_and(|p| p.id == goal.id);
                let status_changed = previous.as_ref().is_none_or(|p| p.status != goal.status);
                if !same {
                    Body::GoalSet { goal }
                } else if status_changed && goal.status == GoalStatus::Completed {
                    Body::GoalMet { goal }
                } else if status_changed && goal.status == GoalStatus::Blocked {
                    let reason = goal
                        .blocker
                        .as_ref()
                        .map(|b| b.blocker.clone())
                        .or_else(|| goal.reason.clone())
                        .unwrap_or_else(|| note.clone());
                    Body::GoalGivenUp { goal, reason }
                } else {
                    Body::GoalChanged { goal, note }
                }
            }
        };
        vec![body]
    }

    fn harness(&self, run: &str, event: &HarnessEvent) -> Vec<Body> {
        let run = run.to_string();
        let body = match event {
            HarnessEvent::Started {
                plan_digest,
                bundle_digest,
                input_digest,
            } => Body::RunStarted {
                run,
                plan_digest: plan_digest.clone(),
                bundle_digest: bundle_digest.clone(),
                input_digest: input_digest.clone(),
            },
            HarnessEvent::StepStarted { step, primitive } => Body::StepStarted {
                run,
                step: step.clone(),
                primitive: primitive.clone(),
                item: None,
                attempt: None,
                environment: self.environment.clone(),
                repositories: Vec::new(),
            },
            HarnessEvent::ItemStarted {
                step,
                item,
                attempt,
                ..
            } => Body::StepStarted {
                run,
                step: step.clone(),
                primitive: "item".into(),
                item: Some(item.clone()),
                attempt: Some(*attempt),
                environment: self.environment.clone(),
                repositories: Vec::new(),
            },
            HarnessEvent::StepCompleted {
                step,
                call_id,
                duration_ms,
            } => attempt(run, step, AttemptOutcome::Completed, None, None)
                .with_call(call_id.clone(), Some(*duration_ms)),
            HarnessEvent::ItemCompleted { step, item, .. } => {
                attempt(run, step, AttemptOutcome::Completed, Some(item), None)
            }
            HarnessEvent::ItemFailed {
                step, item, reason, ..
            } => attempt(
                run,
                step,
                AttemptOutcome::Failed,
                Some(item),
                Some(reason.clone()),
            ),
            HarnessEvent::TurnRetried { step, reason, .. } => attempt(
                run,
                step,
                AttemptOutcome::Retried,
                None,
                Some(reason.clone()),
            ),
            HarnessEvent::GateEvaluated {
                step,
                passed,
                kind,
                exit_code,
            } => Body::GateVerdict {
                run,
                step: step.clone(),
                passed: *passed,
                gate: kind.clone(),
                exit_code: *exit_code,
            },
            HarnessEvent::Verified { verifier, ok } => Body::GateVerdict {
                run,
                step: verifier.clone(),
                passed: *ok,
                gate: "verifier".into(),
                exit_code: None,
            },
            HarnessEvent::Published { step, files, .. } => {
                return files
                    .iter()
                    .map(|file| Body::ArtifactPublished {
                        run: Some(run.clone()),
                        step: Some(step.clone()),
                        path: file.path.clone(),
                        digest: file.digest.clone(),
                        version: None,
                    })
                    .collect();
            }
            HarnessEvent::Completed { outcome } => Body::RunEnded {
                run,
                conclusion: RunConclusion::Completed,
                outcome: Some(outcome.clone()),
                reason: None,
            },
            HarnessEvent::Failed {
                step,
                code,
                message,
                ..
            } => {
                return vec![
                    attempt(
                        run.clone(),
                        step,
                        AttemptOutcome::Failed,
                        None,
                        Some(message.clone()),
                    ),
                    Body::RunEnded {
                        run,
                        conclusion: if code == "cancelled" {
                            RunConclusion::Cancelled
                        } else {
                            RunConclusion::Failed
                        },
                        outcome: None,
                        reason: Some(format!("{code}: {message}")),
                    },
                ];
            }
            HarnessEvent::BudgetExhausted {
                budget,
                consumed,
                limit,
            } => Body::RunEnded {
                run,
                conclusion: RunConclusion::Stopped,
                outcome: None,
                reason: Some(format!("budget {budget} exhausted ({consumed} of {limit})")),
            },
            other => Body::RunProgress {
                run,
                event: other.clone(),
            },
        };
        vec![body]
    }
}

fn attempt(
    run: String,
    step: &str,
    outcome: AttemptOutcome,
    item: Option<&String>,
    reason: Option<String>,
) -> Body {
    Body::AttemptEnded {
        run,
        step: step.to_string(),
        outcome,
        item: item.cloned(),
        call_id: None,
        duration_ms: None,
        reason,
        repositories: Vec::new(),
    }
}

impl Body {
    fn with_call(mut self, call: Option<String>, duration: Option<u64>) -> Self {
        if let Self::AttemptEnded {
            call_id,
            duration_ms,
            ..
        } = &mut self
        {
            *call_id = call;
            *duration_ms = duration;
        }
        self
    }
}
