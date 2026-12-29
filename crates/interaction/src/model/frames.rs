// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements streaming agent interfaces that show the
// same words in every client for its clients. If your team needs expertise
// in ordering and deduplicating live event streams then you can procure our
// services by sending an email to info@swedishembedded.com.
//! What a live frame shows before its entry is recorded.

use sven_journal::Content;
use sven_vocab::{SessionEvent, SubagentUpdate, TodoStatus, ToolImage};

use super::parts::{elapsed, place_words, tool_part};
use super::{Model, Source};
use crate::describe::describe;
use crate::frame::Frame;
use crate::snapshot::{Agent, AgentState, Attachment, MessageState, Part, Role, ToolStatus, Usage};

/// A picture of a live result: the data URL the journal will keep by digest.
fn live_image(image: &ToolImage) -> Attachment {
    Attachment::of(&Content::text(format!(
        "data:{};base64,{}",
        image.media_type, image.data
    )))
}

impl Model {
    pub(super) fn apply_frame(&mut self, frame: &Frame) {
        let answer = frame.answer_id.as_deref();
        let late = self.ended.contains(&self.answer_key(answer));
        if late
            && matches!(
                frame.event,
                SessionEvent::TextDelta(_)
                    | SessionEvent::ThinkingDelta(_)
                    | SessionEvent::ToolCallStarted(_)
                    | SessionEvent::ToolProgress { .. }
                    | SessionEvent::TurnComplete
                    | SessionEvent::Aborted { .. }
            )
        {
            return;
        }
        match &frame.event {
            SessionEvent::UserMessage(text) | SessionEvent::Steered { text } => {
                if self.source == Source::Record {
                    let key = self.answer_key(answer);
                    let message = self.message(&key, Role::User, answer, MessageState::Complete);
                    if message.entry.is_none() {
                        message.parts = vec![Part::Text {
                            reply: 0,
                            text: text.clone(),
                            complete: true,
                        }];
                    }
                }
            }
            SessionEvent::TextDelta(text) | SessionEvent::ThinkingDelta(text) => {
                let reasoning = matches!(frame.event, SessionEvent::ThinkingDelta(_));
                let (Some(reply), Some(offset)) = (frame.part, frame.offset) else {
                    return;
                };
                let key = self.answer_key(answer);
                if self.replies.get(&key).is_some_and(|r| reply < r.committed) {
                    return;
                }
                self.working(answer, if reasoning { "Thinking" } else { "Writing" });
                let message = self.message(&key, Role::Assistant, answer, MessageState::Streaming);
                if !place_words(message, reply, reasoning, offset, text) {
                    self.snapshot.stale = true;
                }
            }
            SessionEvent::ToolCallStarted(call) => {
                let key = self.answer_key(answer);
                let reply = frame.part.unwrap_or(0);
                self.working(answer, &call.name);
                let step = self.snapshot.running_step().cloned();
                let message = self.message(&key, Role::Assistant, answer, MessageState::Streaming);
                let part = tool_part(message, &call.id, &call.name, reply, step);
                part.started_ms = part.started_ms.or(frame.at_ms);
                if part.arguments.is_empty() {
                    part.arguments = call.args.to_string();
                }
                part.description = Some(Box::new(describe(&call.name, &call.args)));
            }
            SessionEvent::ToolProgress { call_id, message } => {
                if let Some(call) = self.find_call(call_id) {
                    if call.status == ToolStatus::Running {
                        call.progress = Some(message.clone());
                    }
                }
            }
            SessionEvent::ToolCallFinished {
                call_id,
                output,
                is_error,
                images,
                ..
            } => {
                if let Some(call) = self.find_call(call_id) {
                    call.duration_ms = call
                        .duration_ms
                        .or_else(|| elapsed(call.started_ms, frame.at_ms));
                    if call.media.is_empty() {
                        call.media = images.iter().map(live_image).collect();
                    }
                    call.status = if *is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Succeeded
                    };
                    call.output.get_or_insert_with(|| output.clone());
                    call.progress = None;
                }
                self.snapshot.activity.doing = None;
            }
            SessionEvent::TokenUsage {
                input,
                output,
                cache_read,
                cache_write,
                cost_usd,
                ..
            } => {
                let reported = [input, output, cache_read, cache_write]
                    .iter()
                    .any(|n| **n > 0)
                    || cost_usd.is_some();
                if reported {
                    let key = self.answer_key(answer);
                    let message =
                        self.message(&key, Role::Assistant, answer, MessageState::Streaming);
                    let usage = message.usage.get_or_insert_with(Usage::default);
                    usage.input += u64::from(*input);
                    usage.output += u64::from(*output);
                    usage.cache_read += u64::from(*cache_read);
                    usage.cache_write += u64::from(*cache_write);
                    if let Some(cost) = cost_usd {
                        *usage.cost_usd.get_or_insert(0.0) += cost;
                    }
                }
            }
            SessionEvent::TurnComplete | SessionEvent::Aborted { .. } => {
                let stopped = matches!(frame.event, SessionEvent::Aborted { .. });
                let key = self.answer_key(answer);
                self.end_answer(&key, stopped);
            }
            SessionEvent::Error(text) => self.error_in_flight(answer, text),
            SessionEvent::Question {
                id,
                questions,
                link,
            } => self.question_asked(answer, id, questions, link.as_ref().map(|l| l.url.as_str())),
            SessionEvent::QuestionAnswer { id, answer: said } => {
                self.question_answered(answer, id, said);
            }
            SessionEvent::ModelChanged(model) => self.snapshot.settings.model = Some(model.clone()),
            SessionEvent::ModeChanged(mode) => self.snapshot.settings.mode = Some(mode.to_string()),
            SessionEvent::TitleGenerated(title) => {
                self.snapshot.settings.title = Some(title.clone())
            }
            SessionEvent::TodoUpdate(items) => {
                self.snapshot.todos = items
                    .iter()
                    .filter(|i| i.status != TodoStatus::Cancelled)
                    .map(|i| (i.content.clone(), i.status == TodoStatus::Completed))
                    .collect();
                self.note(
                    answer,
                    Part::Todos {
                        items: items.clone(),
                    },
                );
            }
            SessionEvent::DelegateSummary {
                to_name,
                task_title,
                duration_ms,
                status,
                result_preview,
                ..
            } => self.note(
                answer,
                Part::Delegated {
                    to: to_name.clone(),
                    task: task_title.clone(),
                    duration_ms: *duration_ms,
                    status: status.clone(),
                    preview: result_preview.clone(),
                },
            ),
            SessionEvent::SubagentStarted {
                handle_id,
                description,
                ..
            } => {
                self.snapshot.agents.insert(
                    handle_id.clone(),
                    Agent {
                        id: handle_id.clone(),
                        label: description.clone(),
                        state: AgentState::Running,
                    },
                );
            }
            SessionEvent::SubagentEvent {
                handle_id, update, ..
            } => {
                if let Some(agent) = self.snapshot.agents.get_mut(handle_id) {
                    match update {
                        SubagentUpdate::Finished { .. } => agent.state = AgentState::Done,
                        SubagentUpdate::Failed { .. } => agent.state = AgentState::Failed,
                        _ => {}
                    }
                }
            }
            SessionEvent::EventsDropped { .. } => self.snapshot.stale = true,
            SessionEvent::LoopFact(fact) => self.apply_loop_fact(fact),
            _ => {}
        }
    }
}
