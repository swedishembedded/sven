// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements one consistent view of agent work across
// terminals, browsers and editors for its clients. If your team needs
// expertise in event-sourced agent interfaces then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The transcript from the interaction model (SL-SPEC-004 IM-10, first
//! step): the segments the terminal draws, built from the model's snapshot
//! instead of from the events one by one: the person's messages, the
//! answers' text and reasoning, the tool calls and their results, errors,
//! compactions, the task list as it changed and delegated work. The parity
//! test below proves it equals what the event path builds. Until the
//! terminal draws from it (and editing, rerun and removal are journal
//! rewrites the model shows), this module is the parity proof, built for
//! tests.

use sven_interaction::snapshot::{Part, Role as ModelRole, Snapshot, ToolStatus};
use sven_model::{FunctionCall, Message, MessageContent, Role};

use crate::chat::segment::ChatSegment;

/// The segments of `snapshot`'s messages, in order.
pub(crate) fn segments_from_snapshot(snapshot: &Snapshot) -> Vec<ChatSegment> {
    let mut out = Vec::new();
    for message in &snapshot.messages {
        match message.role {
            ModelRole::User => {
                out.push(ChatSegment::Message(Message::user(message.text())));
            }
            ModelRole::Assistant => {
                for part in &message.parts {
                    match part {
                        Part::Reasoning { text, .. } if !text.is_empty() => {
                            out.push(ChatSegment::Thinking {
                                content: text.clone(),
                            });
                        }
                        Part::Text { text, .. } if !text.is_empty() => {
                            out.push(ChatSegment::Message(Message::assistant(text)));
                        }
                        Part::Tool(call) => {
                            out.push(ChatSegment::Message(Message {
                                role: Role::Assistant,
                                content: MessageContent::ToolCall {
                                    tool_call_id: call.call_id.clone(),
                                    function: FunctionCall {
                                        name: call.tool.clone(),
                                        arguments: call.arguments.clone(),
                                    },
                                },
                                reasoning: None,
                                sampled: None,
                            }));
                            if let Some(output) = &call.output {
                                let failed = call.status == ToolStatus::Failed;
                                out.push(ChatSegment::Message(Message::tool_result(
                                    &call.call_id,
                                    sven_vocab::tool_result_history_text(output.clone(), failed),
                                )));
                            }
                        }
                        Part::Error { text } => out.push(ChatSegment::Error(text.clone())),
                        Part::Compaction {
                            tokens_before,
                            tokens_after,
                            strategy,
                            round,
                            summary,
                        } => out.push(ChatSegment::ContextCompacted {
                            tokens_before: *tokens_before,
                            tokens_after: *tokens_after,
                            strategy: strategy.clone(),
                            turn: *round,
                            summary: summary.clone(),
                        }),
                        Part::Todos { items } => out.push(ChatSegment::TodoUpdate(items.clone())),
                        Part::Delegated {
                            to,
                            task,
                            duration_ms,
                            status,
                            preview,
                        } => out.push(ChatSegment::DelegateSummary {
                            to_name: to.clone(),
                            task_title: task.clone(),
                            duration_ms: *duration_ms,
                            status: status.clone(),
                            result_preview: preview.clone(),
                            expanded: false,
                            inner: Vec::new(),
                        }),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use sven_machines::AgentEvent;
    use sven_vocab::ToolCall;

    /// A segment as the parity test compares it: its kind and its text.
    fn described(segments: &[ChatSegment]) -> Vec<String> {
        segments
            .iter()
            .map(|s| match s {
                ChatSegment::Thinking { content } => format!("thinking: {content}"),
                ChatSegment::Message(m) => match (&m.role, &m.content) {
                    (Role::User, MessageContent::Text(t)) => format!("person: {t}"),
                    (Role::Assistant, MessageContent::Text(t)) => format!("answer: {t}"),
                    (
                        _,
                        MessageContent::ToolCall {
                            tool_call_id,
                            function,
                        },
                    ) => {
                        format!(
                            "call {tool_call_id}: {} {}",
                            function.name, function.arguments
                        )
                    }
                    (
                        _,
                        MessageContent::ToolResult {
                            tool_call_id,
                            content,
                        },
                    ) => {
                        format!("result {tool_call_id}: {content:?}")
                    }
                    other => format!("other: {other:?}"),
                },
                ChatSegment::Error(text) => format!("error: {text}"),
                ChatSegment::ContextCompacted {
                    tokens_before,
                    tokens_after,
                    strategy,
                    turn,
                    summary,
                } => format!(
                    "compaction: {tokens_before} -> {tokens_after} {strategy} round {turn} {summary:?}"
                ),
                ChatSegment::TodoUpdate(items) => format!("todos: {items:?}"),
                ChatSegment::DelegateSummary {
                    to_name,
                    task_title,
                    duration_ms,
                    status,
                    result_preview,
                    ..
                } => format!(
                    "delegated: {to_name} {task_title} {duration_ms} {status} {result_preview}"
                ),
            })
            .collect()
    }

    async fn run(events: Vec<AgentEvent>) -> App {
        let (mut app, _rx) = App::for_testing();
        let sid = app.sessions.active_id.clone();
        for e in events {
            app.handle_agent_event(sid.clone(), e).await;
        }
        app
    }

    fn call(id: &str, name: &str, args: serde_json::Value) -> AgentEvent {
        AgentEvent::ToolCallStarted(ToolCall {
            id: id.into(),
            name: name.into(),
            args,
        })
    }

    fn finished(id: &str, name: &str, output: &str, is_error: bool) -> AgentEvent {
        AgentEvent::ToolCallFinished {
            call_id: id.into(),
            tool_name: name.into(),
            output: output.into(),
            is_error,
            images: Vec::new(),
            artifacts: Vec::new(),
        }
    }

    /// One reply as the turn sends it (`stream_turn`): its words streamed,
    /// its reasoning, its text complete, its calls started, then the reply
    /// filed with all of them.
    fn reply(
        text: &str,
        reasoning: &str,
        calls: &[(&str, &str, serde_json::Value)],
    ) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        if !reasoning.is_empty() {
            events.push(AgentEvent::ThinkingDelta(reasoning.into()));
            events.push(AgentEvent::ThinkingComplete(reasoning.into()));
        }
        if !text.is_empty() {
            events.push(AgentEvent::TextDelta(text.into()));
            events.push(AgentEvent::TextComplete(text.into()));
        }
        for (id, name, args) in calls {
            events.push(call(id, name, args.clone()));
        }
        events.push(AgentEvent::ReplyFiled(sven_vocab::SampledReply {
            text: text.into(),
            reasoning: reasoning.into(),
            calls: calls
                .iter()
                .map(|(id, name, args)| sven_vocab::SampledCall {
                    id: (*id).into(),
                    name: (*name).into(),
                    arguments: args.to_string(),
                })
                .collect(),
            sampled: None,
            finish: sven_vocab::ReplyFinish::Stop,
        }));
        events
    }

    /// IM-10: for the person's messages, answers, reasoning and tool calls
    /// with their results, the model builds the transcript the event path
    /// builds, from the events in the order a turn sends them.
    #[tokio::test]
    async fn the_model_builds_the_transcript_the_events_build() {
        let path = serde_json::json!({"path": "."});
        let nope = serde_json::json!({"path": "nope"});
        let scripts: Vec<Vec<AgentEvent>> = vec![
            [
                vec![AgentEvent::UserMessage("hello".into())],
                reply("Hi there.", "", &[]),
                vec![AgentEvent::TurnComplete],
            ]
            .concat(),
            [
                vec![AgentEvent::UserMessage("what is here?".into())],
                reply(
                    "Let me look.",
                    "Look first.",
                    &[
                        ("c1", "list_dir", path.clone()),
                        ("c2", "read_file", nope.clone()),
                    ],
                ),
                vec![
                    finished("c1", "list_dir", "README.md", false),
                    finished("c2", "read_file", "no such file", true),
                ],
                reply("One file.", "", &[]),
                vec![AgentEvent::TurnComplete],
                vec![AgentEvent::UserMessage("thanks".into())],
                reply("You are welcome.", "", &[]),
                vec![AgentEvent::TurnComplete],
            ]
            .concat(),
            // Errors, a compaction, the task list and delegated work, in the
            // middle of an answer, keep their place.
            [
                vec![AgentEvent::UserMessage("tidy the build".into())],
                vec![AgentEvent::TodoUpdate(vec![sven_vocab::TodoItem {
                    id: "1".into(),
                    content: "read the Makefile".into(),
                    status: sven_vocab::TodoStatus::InProgress,
                }])],
                reply("Reading it.", "", &[("c1", "read_file", path.clone())]),
                vec![
                    finished("c1", "read_file", "all: build", false),
                    AgentEvent::Error("the model timed out; retrying".into()),
                    AgentEvent::ContextCompacted {
                        tokens_before: 9000,
                        tokens_after: 1200,
                        strategy: sven_vocab::CompactionStrategyUsed::Structured,
                        turn: 2,
                        summary: Some("Read the Makefile.".into()),
                    },
                    AgentEvent::DelegateSummary {
                        to_name: "builder".into(),
                        task_title: "run the build".into(),
                        duration_ms: 1500,
                        status: "completed".into(),
                        result_preview: "built".into(),
                    },
                ],
                reply("Done.", "", &[]),
                vec![AgentEvent::TurnComplete],
            ]
            .concat(),
            // Stopped while writing: the words so far stay.
            vec![
                AgentEvent::UserMessage("write a long story".into()),
                AgentEvent::TextDelta("Once upon".into()),
                AgentEvent::Aborted {
                    partial_text: "Once upon".into(),
                },
            ],
        ];
        for events in scripts {
            let app = run(events).await;
            let from_events = described(app.chat.segments());
            let from_model = described(&segments_from_snapshot(app.active_snapshot().unwrap()));
            assert_eq!(from_model, from_events);
        }
    }
}
