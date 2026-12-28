// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose recorded sessions can be
// trained on as they ran, for its clients. If your team needs expertise in
// agent trajectories as training data then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Where a conversation stops extending what it sent before.
//!
//! A session is a list of segments: within one, every request sends the
//! previous request's system prompt and tools unchanged and its history
//! followed by what came since. A request that does not (a compaction, a
//! system prompt or a tool list that changed) starts the next segment, and
//! [`Segments::observe`] says so, with the cause, so the rewrite is an event
//! of its own and a trainer merges each segment into one record.

use std::collections::{HashMap, HashSet};

use sven_model::served::{served_message, ServedParts};
use sven_model::{Message, ToolSchema};
use sven_vocab::served_prompt::{span_sha256, system_sha256, ReplacedSpan, ServedPrompt};
use sven_vocab::ContextRewrite;

/// What each thread sent with its last request.
#[derive(Default)]
pub(crate) struct Segments {
    threads: HashMap<String, Sent>,
}

struct Sent {
    segment: u32,
    system: String,
    tools: Vec<String>,
    /// A digest of each history message, system prompt excluded.
    history: Vec<String>,
    /// Every tool definition the thread has sent, by digest.
    defined: HashSet<String>,
}

/// What [`Segments::observe`] found about one request.
pub(crate) struct Observed {
    /// The request's prompt digest, with what changed of its system prompt
    /// and tools.
    pub(crate) served: ServedPrompt,
    /// When the request does not extend the thread's previous one: the
    /// segment it opens, why, and what its history kept and replaced (when
    /// the history is what does not extend).
    pub(crate) rewrite: Option<(u32, ContextRewrite, Option<ReplacedSpan>)>,
}

impl Segments {
    /// Notes the request `thread` is about to send. When it does not extend
    /// the thread's previous request, the segment it starts and why.
    pub(crate) fn observe(
        &mut self,
        thread: &str,
        messages: &[Message],
        tools: &[ToolSchema],
    ) -> Observed {
        let parts = ServedParts::of(messages, tools);
        let system = system_sha256(&parts.system);
        let before = self.threads.remove(thread);
        let mut defined = before
            .as_ref()
            .map(|b| b.defined.clone())
            .unwrap_or_default();
        let tool_definitions: Vec<serde_json::Value> = tools
            .iter()
            .zip(&parts.tools)
            .filter(|(_, digest)| defined.insert((*digest).clone()))
            .map(|(tool, _)| {
                serde_json::json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.parameters,
                })
            })
            .collect();
        let system_changed = before.as_ref().is_none_or(|b| b.system != system);
        let tools_changed = before.as_ref().is_none_or(|b| b.tools != parts.tools);
        let served = ServedPrompt {
            sha256: parts.sha256,
            system: system_changed.then(|| parts.system.clone()),
            tools: tools_changed.then(|| parts.tools.clone()),
            tool_definitions,
        };
        let mut rewrite = None;
        let mut segment = 0;
        if let Some(before) = &before {
            let history_extends = parts.history.starts_with(&before.history);
            let cause = if before.system != system {
                Some(ContextRewrite::System)
            } else if before.tools != parts.tools {
                Some(ContextRewrite::Tools)
            } else if !history_extends {
                Some(ContextRewrite::History)
            } else {
                None
            };
            segment = before.segment + u32::from(cause.is_some());
            if let Some(cause) = cause {
                let replaced = (!history_extends).then(|| {
                    let kept = before
                        .history
                        .iter()
                        .zip(&parts.history)
                        .take_while(|(a, b)| a == b)
                        .count();
                    ReplacedSpan {
                        kept: u32::try_from(kept).unwrap_or(u32::MAX),
                        sha256: span_sha256(&before.history[kept..]),
                        replacement: messages
                            .iter()
                            .filter_map(served_message)
                            .skip(kept)
                            .collect(),
                    }
                });
                rewrite = Some((segment, cause, replaced));
            }
        }
        self.threads.insert(
            thread.to_string(),
            Sent {
                segment,
                system,
                tools: parts.tools,
                history: parts.history,
                defined,
            },
        );
        Observed { served, rewrite }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str) -> ToolSchema {
        ToolSchema {
            name: name.into(),
            description: "d".into(),
            parameters: serde_json::json!({"type": "object"}),
            is_mcp: false,
            strict: false,
        }
    }

    fn rewrite(observed: Observed) -> Option<(u32, ContextRewrite)> {
        observed.rewrite.map(|(segment, cause, _)| (segment, cause))
    }

    #[test]
    fn a_request_that_does_not_extend_the_last_starts_a_segment_and_says_why() {
        let mut segments = Segments::default();
        let mut history = vec![Message::system("you are an agent"), Message::user("go")];
        let tools = [tool("shell")];
        let more = [tool("shell"), tool("read")];
        assert_eq!(rewrite(segments.observe("t", &history, &tools)), None);
        history.push(Message::assistant("ok"));
        history.push(Message::user("more"));
        assert_eq!(
            rewrite(segments.observe("t", &history, &tools)),
            None,
            "an extension"
        );
        history[0] = Message::system("you are an agent; it is 12:00");
        assert_eq!(
            rewrite(segments.observe("t", &history, &tools)),
            Some((1, ContextRewrite::System))
        );
        assert_eq!(
            rewrite(segments.observe("t", &history, &more)),
            Some((2, ContextRewrite::Tools))
        );
        let compacted = vec![
            history[0].clone(),
            Message::user("notes: did things"),
            Message::user("more"),
        ];
        assert_eq!(
            rewrite(segments.observe("t", &compacted, &more)),
            Some((3, ContextRewrite::History))
        );
        assert_eq!(
            rewrite(segments.observe("other", &compacted, &tools)),
            None,
            "threads are apart"
        );
    }

    #[test]
    fn a_request_says_what_changed_and_what_replaced_the_history() {
        let mut segments = Segments::default();
        let tools = [tool("shell")];
        let first = vec![
            Message::system("be brief"),
            Message::user("go"),
            Message::assistant("ok"),
        ];
        let observed = segments.observe("t", &first, &tools);
        assert_eq!(observed.served.system, Some(vec!["be brief".to_string()]));
        assert_eq!(observed.served.tools.as_ref().map(Vec::len), Some(1));
        assert_eq!(observed.served.tool_definitions.len(), 1);
        let mut next = first.clone();
        next.push(Message::user("more"));
        let observed = segments.observe("t", &next, &tools);
        assert_eq!(observed.served.system, None, "unchanged, not repeated");
        assert_eq!(observed.served.tools, None);
        assert!(observed.served.tool_definitions.is_empty());
        let compacted = vec![
            Message::system("be brief"),
            Message::user("notes: said go"),
            Message::user("more"),
        ];
        let (_, cause, replaced) = segments
            .observe("t", &compacted, &tools)
            .rewrite
            .expect("a rewrite");
        assert_eq!(cause, ContextRewrite::History);
        let replaced = replaced.expect("what replaced the history");
        assert_eq!(replaced.kept, 0);
        let dropped: Vec<String> = next[1..]
            .iter()
            .filter_map(served_message)
            .map(|m| sven_vocab::served_prompt::message_sha256(&m))
            .collect();
        assert_eq!(replaced.sha256, span_sha256(&dropped));
        assert_eq!(
            replaced.replacement,
            compacted[1..]
                .iter()
                .filter_map(served_message)
                .collect::<Vec<_>>()
        );
    }
}
