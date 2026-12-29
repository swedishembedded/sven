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

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use sven_vocab::goal::{Goal, GoalStatus};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::loop_plan::VerdictStatus;
use sven_vocab::served_prompt::ServedPrompt;
use sven_vocab::{NoticeFrom, ResultRecord, SessionEvent, SubagentUpdate};

use crate::body::{
    AttemptOutcome, Body, Content, ContextCause, DiagnosticKind, Environment, Role, RunConclusion,
    ThreadWhat,
};
use crate::kept::KeptOutput;

/// One entry body the fold derived, and the thread it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Folded {
    pub thread: String,
    pub body: Body,
}

/// What a delegated agent has said of its turn so far: its words arrive in
/// pieces, and become one message when it calls a tool or ends.
#[derive(Debug, Default)]
struct DelegatedTurn {
    text: String,
    reasoning: String,
}

/// What `event`, the end of a request, says changed of what the request was
/// sent with; `None` when nothing did.
fn served(event: &SessionEvent) -> Option<&ServedPrompt> {
    let SessionEvent::TokenUsage { breakdown, .. } = event else {
        return None;
    };
    let served = breakdown.as_ref()?.served.as_ref()?;
    (served.system.is_some() || served.tools.is_some()).then_some(served)
}

/// The longest title a nested thread is opened with: readers take a longer
/// text as not given.
const MAX_TITLE: usize = 120;

/// The title of a thread opened by `description`, or by `fallback` when the
/// description says nothing.
fn title_of(description: &str, fallback: &str) -> String {
    let line = description.lines().find(|l| !l.trim().is_empty());
    let text = line.map_or(fallback, str::trim);
    text.chars().take(MAX_TITLE).collect()
}

/// The thread a delegated agent's turns go to.
fn delegated_thread(handle_id: &str) -> String {
    format!("agent-{handle_id}")
}

/// The fold's state between events.
#[derive(Debug, Default)]
pub struct EventFold {
    /// What the model was shown of a call, and what its tool said of its
    /// output beyond the text, by call id, until it finishes.
    shown: HashMap<String, (String, Option<Box<ResultRecord>>)>,
    /// The goal as the last update left it.
    goal: Option<Goal>,
    /// Where this writer's steps run, recorded on every step it starts.
    environment: Option<Environment>,
    /// Each running delegated agent's turn, by its handle.
    delegated: HashMap<String, DelegatedTurn>,
    /// The conversation's model and mode as the last change left them.
    settings: (Option<String>, Option<String>),
    /// What the last request was sent with.
    offered: Offered,
}

/// What a thread's requests are sent with beside its messages, put together
/// from what each request says changed.
#[derive(Debug, Default)]
struct Offered {
    system: Vec<String>,
    /// The digests of the tools offered, in order.
    tools: Vec<String>,
    /// Every definition seen, by its digest.
    definitions: HashMap<String, serde_json::Value>,
}

impl Offered {
    /// Takes what `served` says changed.
    fn take(&mut self, served: &ServedPrompt) {
        if let Some(system) = &served.system {
            self.system.clone_from(system);
        }
        if let Some(tools) = &served.tools {
            // A thread defines each tool once. Its first request defines all
            // it offers, also where this fold saw them on an earlier build.
            let mut seen = HashSet::new();
            let offered: Vec<&String> = tools.iter().filter(|d| seen.insert(*d)).collect();
            let all = offered.len() == served.tool_definitions.len();
            let defined: Vec<String> = offered
                .into_iter()
                .filter(|d| all || !self.definitions.contains_key(*d))
                .cloned()
                .collect();
            self.definitions
                .extend(defined.into_iter().zip(served.tool_definitions.clone()));
            self.tools.clone_from(tools);
        }
    }

    fn body(&self, model: Option<String>) -> Body {
        let tools: Vec<&serde_json::Value> = self
            .tools
            .iter()
            .filter_map(|digest| self.definitions.get(digest))
            .collect();
        Body::RequestContext {
            model,
            system: self.system.iter().map(Content::text).collect(),
            tools: Content::text(serde_json::json!(tools).to_string()),
        }
    }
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

    /// The whole output of the call `call_id`, as its result carries it.
    pub(crate) fn whole_output(&self, call_id: &str) -> Option<Arc<KeptOutput>> {
        KeptOutput::of(self.shown.get(call_id)?.1.as_ref()?)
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
                | SessionEvent::ResponseSampled(_)
                | SessionEvent::ModelWaiting { .. }
                | SessionEvent::ContextBudget(_)
                | SessionEvent::Transition { .. }
        ) || matches!(event, SessionEvent::TokenUsage { .. }) && served(event).is_none()
    }

    /// The entries `event` adds to the journal, in order, of a writer on
    /// `thread`; none for a live stream event. A delegated agent's turns go
    /// to a thread of their own, opened by a `thread_opened` entry that names
    /// `thread` as its parent (the agent does not see the conversation that
    /// delegated to it).
    pub fn observe(&mut self, event: &SessionEvent, thread: &str) -> Vec<Folded> {
        let on = |thread: &str, bodies: Vec<Body>| -> Vec<Folded> {
            bodies
                .into_iter()
                .map(|body| Folded {
                    thread: thread.to_string(),
                    body,
                })
                .collect()
        };
        match event {
            SessionEvent::SubagentStarted {
                call_id,
                handle_id,
                description,
                prompt,
                ..
            } => {
                let child = delegated_thread(handle_id);
                self.delegated
                    .insert(handle_id.clone(), DelegatedTurn::default());
                let opened = Body::ThreadOpened {
                    thread: child.clone(),
                    parent: thread.to_string(),
                    what: ThreadWhat::Agent,
                    opened_by: title_of(description, call_id),
                    run: None,
                    step: None,
                    item: None,
                    attempt: None,
                    call: Some(call_id.clone()),
                };
                on(
                    &child,
                    vec![opened, Body::message(Role::User, prompt.clone())],
                )
            }
            SessionEvent::SubagentEvent {
                handle_id, update, ..
            } => {
                let bodies = self.delegated(handle_id, update);
                on(&delegated_thread(handle_id), bodies)
            }
            other => on(thread, self.bodies(other)),
        }
    }

    /// What one update of a delegated agent adds to its thread.
    fn delegated(&mut self, handle_id: &str, update: &SubagentUpdate) -> Vec<Body> {
        let turn = self.delegated.entry(handle_id.to_string()).or_default();
        let said = |turn: &mut DelegatedTurn, fallback: &str| -> Option<Body> {
            let mut text = std::mem::take(&mut turn.text);
            let reasoning = std::mem::take(&mut turn.reasoning);
            if text.is_empty() {
                text = fallback.to_string();
            }
            (!text.is_empty() || !reasoning.is_empty()).then(|| Body::Message {
                role: Role::Assistant,
                content: Content::text(text),
                reasoning: (!reasoning.is_empty()).then(|| Content::text(reasoning)),
                attachments: Vec::new(),
                origin: None,
            })
        };
        match update {
            SubagentUpdate::TextDelta(text) => {
                turn.text.push_str(text);
                Vec::new()
            }
            SubagentUpdate::ThinkingDelta(text) => {
                turn.reasoning.push_str(text);
                Vec::new()
            }
            SubagentUpdate::ToolCallStarted { id, name, args } => said(turn, "")
                .into_iter()
                .chain([Body::ToolCall {
                    call_id: id.clone(),
                    tool: name.clone(),
                    arguments: Content::text(args.to_string()),
                }])
                .collect(),
            SubagentUpdate::ToolCallFinished {
                id,
                name,
                output,
                is_error,
            } => vec![Body::ToolResult {
                call_id: id.clone(),
                tool: name.clone(),
                is_error: *is_error,
                output: Content::text(output.clone()),
                shown: None,
                images: Vec::new(),
                artifacts: Vec::new(),
                cut: None,
                file: None,
                failure: None,
                entities: Vec::new(),
            }],
            SubagentUpdate::Finished { final_text } => {
                let said = said(turn, final_text);
                self.delegated.remove(handle_id);
                said.into_iter().collect()
            }
            SubagentUpdate::Failed { reason } => {
                let said = said(turn, "");
                self.delegated.remove(handle_id);
                said.into_iter()
                    .chain([Body::DiagnosticFlag {
                        flag: DiagnosticKind::Error,
                        detail: reason.clone(),
                        refs: Vec::new(),
                    }])
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn settings_body(&self) -> Body {
        Body::SettingsChanged {
            model: self.settings.0.clone(),
            mode: self.settings.1.clone(),
            by: None,
        }
    }

    /// The entries an event of the writer's own thread adds.
    fn bodies(&mut self, event: &SessionEvent) -> Vec<Body> {
        match event {
            SessionEvent::UserMessage(text) | SessionEvent::Steered { text } => {
                vec![Body::message(Role::User, text.clone())]
            }
            SessionEvent::NoteFiled(text) => vec![Body::message(Role::Note, text.clone())],
            SessionEvent::ModelChanged(model) => {
                self.settings.0 = Some(model.clone());
                vec![self.settings_body()]
            }
            SessionEvent::ModeChanged(mode) => {
                self.settings.1 = Some(mode.to_string());
                vec![self.settings_body()]
            }
            SessionEvent::TurnComplete => vec![Body::TurnEnded {
                stopped: false,
                partial: None,
            }],
            SessionEvent::Aborted { partial_text } => vec![Body::TurnEnded {
                stopped: true,
                partial: (!partial_text.is_empty()).then(|| Content::text(partial_text.clone())),
            }],
            SessionEvent::Notice(notice) => {
                let role = match notice.from {
                    NoticeFrom::Peer => Role::Peer,
                    NoticeFrom::System | NoticeFrom::Loop => Role::Host,
                };
                let mut body = Body::message(role, notice.text.clone());
                if let Body::Message { origin, .. } = &mut body {
                    origin.clone_from(&notice.origin);
                }
                vec![body]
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
                        origin: None,
                    });
                }
                bodies.extend(reply.calls.iter().map(|call| Body::ToolCall {
                    call_id: call.id.clone(),
                    tool: call.name.clone(),
                    arguments: Content::text(call.arguments.clone()),
                }));
                bodies
            }
            SessionEvent::ResultShown {
                call_id,
                shown,
                record,
                ..
            } => {
                self.shown
                    .insert(call_id.clone(), (shown.clone(), record.clone()));
                Vec::new()
            }
            SessionEvent::ToolCallFinished {
                call_id,
                tool_name,
                output,
                is_error,
                artifacts,
                images,
            } => {
                let (shown, record) = self.shown.remove(call_id).unzip();
                let record = record.flatten().map(|r| *r).unwrap_or_default();
                let shown = shown.filter(|shown| shown != output).map(Content::text);
                vec![Body::ToolResult {
                    call_id: call_id.clone(),
                    tool: tool_name.clone(),
                    is_error: *is_error,
                    output: Content::text(output.clone()),
                    shown,
                    images: images
                        .iter()
                        .map(|i| Content::text(format!("data:{};base64,{}", i.media_type, i.data)))
                        .collect(),
                    artifacts: artifacts.iter().map(|a| a.uri.clone()).collect(),
                    cut: record.cut,
                    file: record.file,
                    failure: record.failure.filter(|_| *is_error),
                    entities: record.entities,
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
                turn,
                summary,
            } => vec![Body::ContextTransition {
                segment: None,
                cause: ContextCause::Compaction {
                    strategy: strategy.clone(),
                    tokens_before: *tokens_before,
                    tokens_after: *tokens_after,
                    round: *turn,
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
            SessionEvent::TokenUsage { breakdown, .. } => {
                let Some(served) = served(event) else {
                    return Vec::new();
                };
                self.offered.take(served);
                let model = breakdown.as_ref().and_then(|b| b.requested_model.clone());
                vec![self.offered.body(model)]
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
                    Body::GoalMet {
                        goal,
                        by: None,
                        run: None,
                        step: None,
                    }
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
                artifacts_used: Vec::new(),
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
                artifacts_used: Vec::new(),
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
                trajectory: None,
                audit: None,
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
                        trajectory: None,
                        audit: None,
                    },
                ];
            }
            HarnessEvent::Continued { from_run, carried } => Body::RunContinued {
                run,
                from_run: from_run.clone(),
                carried: carried.clone(),
            },
            HarnessEvent::Superseded { step } => Body::RunEnded {
                run,
                conclusion: RunConclusion::Superseded,
                outcome: None,
                reason: Some(format!("the loop changed; stopped before `{step}`")),
                trajectory: None,
                audit: None,
            },
            HarnessEvent::BudgetExhausted {
                budget,
                consumed,
                limit,
            } => Body::RunEnded {
                run,
                conclusion: RunConclusion::Stopped,
                outcome: None,
                reason: Some(format!("budget {budget} exhausted ({consumed} of {limit})")),
                trajectory: None,
                audit: None,
            },
            HarnessEvent::Goal {
                step,
                change,
                goal,
                by,
            } => step_goal(run, step, change, goal, by.clone()),
            // A verdict of `done` is the step's entry; a `blocked` one is
            // filed with the Blocked step that follows it.
            HarnessEvent::Verdict {
                step,
                item,
                attempt,
                verdict,
                ..
            } if verdict.status == sven_vocab::loop_calls::AnswerStatus::Done => {
                Body::LoopVerdict {
                    run,
                    step: step.clone(),
                    item: item.clone(),
                    attempt: *attempt,
                    status: VerdictStatus::Done,
                    evidence: verdict.evidence.clone(),
                    obstacle: String::new(),
                    needs: verdict.needs.join(", "),
                }
            }
            HarnessEvent::Blocked {
                step,
                item,
                attempt,
                reason,
                evidence,
                needs,
                ..
            } => Body::LoopVerdict {
                run,
                step: step.clone(),
                item: item.clone(),
                attempt: *attempt,
                status: VerdictStatus::Blocked,
                evidence: evidence.clone(),
                obstacle: reason.clone(),
                needs: needs.join(", "),
            },
            HarnessEvent::Filled {
                name,
                source,
                found_at,
                step,
                preview,
            } => Body::LoopFilled {
                field: name.clone(),
                value: Content::text(preview.clone()),
                source: *source,
                found_at: found_at.clone(),
                run: Some(run),
                step: Some(step.clone()),
            },
            other => Body::RunProgress {
                run,
                event: other.clone(),
            },
        };
        vec![body]
    }
}

/// The entry of a change of a loop step's goal: the goal kinds of the
/// conversation's own goal, with the run, the step and the person who
/// decided a goal met.
fn step_goal(run: String, step: &str, change: &str, goal: &Goal, by: Option<String>) -> Body {
    let goal = goal.clone();
    match change {
        "set" => Body::GoalSet { goal },
        "met" => Body::GoalMet {
            goal,
            by,
            run: Some(run),
            step: Some(step.to_string()),
        },
        "given_up" => {
            let reason = goal
                .blocker
                .as_ref()
                .map(|b| b.blocker.clone())
                .or_else(|| goal.reason.clone())
                .unwrap_or_default();
            Body::GoalGivenUp { goal, reason }
        }
        "cleared" => Body::GoalCleared {
            goal_id: Some(goal.id),
            note: by.map(|by| format!("cleared by {by}")).unwrap_or_default(),
        },
        other => Body::GoalChanged {
            goal,
            note: match by {
                Some(by) => format!("{other} by {by}"),
                None => other.to_string(),
            },
        },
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
        artifacts_used: Vec::new(),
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
