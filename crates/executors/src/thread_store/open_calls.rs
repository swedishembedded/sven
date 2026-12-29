// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The tool calls of a thread that no result answers yet: answered on the
//! machine's behalf, and found again after the session that proposed them is
//! gone.

use std::collections::HashMap;

use atif::CallResult;
use sven_hsm::{ProposedToolCall, ToolCallId};
use sven_model::{Message, MessageContent};
use sven_vocab::reply::read_arguments;

use super::{ThreadId, ThreadStore};

/// A call [`ThreadStore::answer_open_calls`] answered on the machine's
/// behalf: the model's id for it, the function it named and the result the
/// thread now holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsweredOpenCall {
    /// The model's id for the call.
    pub call_id: String,
    /// The function the call named.
    pub tool_name: String,
    /// The result the thread now holds for it.
    pub answer: String,
}

impl ThreadStore {
    /// Answers every tool call in `id` that has no result yet, so the thread
    /// is a history a provider accepts. `reasons` maps the model's call id to
    /// why the call was not run; a call without one is answered generically.
    /// Returns the calls it answered, so the caller can say so to observers:
    /// a result that enters the thread unannounced leaves every history
    /// folded from observations one message short.
    pub fn answer_open_calls(
        &mut self,
        id: &str,
        reasons: &HashMap<String, String>,
    ) -> Vec<AnsweredOpenCall> {
        let open: Vec<(String, String)> = self
            .open_calls(id)
            .into_iter()
            .map(|(call, function)| (call.to_string(), function.name.clone()))
            .collect();
        let mut answered = Vec::with_capacity(open.len());
        for (call_id, tool_name) in open {
            let answer = reasons
                .get(&call_id)
                .cloned()
                .unwrap_or_else(|| "The call was not run: it was refused.".to_string());
            self.append(id, Message::tool_result(&call_id, answer.clone()));
            // Answered without running: a failure, shown as the answer says.
            self.record_call_result(CallResult {
                call_id: call_id.clone(),
                is_error: true,
                shown: Some(answer.clone()),
                raw: None,
            });
            answered.push(AnsweredOpenCall {
                call_id,
                tool_name,
                answer,
            });
        }
        answered
    }

    /// The calls in thread `id` that no result answers, as the model made
    /// them: its id for the call and the function it named.
    fn open_calls(&self, id: &str) -> Vec<(&str, &sven_model::FunctionCall)> {
        let Some(thread) = self.threads.get(id) else {
            return Vec::new();
        };
        let answered: std::collections::HashSet<&str> = thread
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id.as_str()),
                _ => None,
            })
            .collect();
        thread
            .iter()
            .filter_map(|m| match &m.content {
                MessageContent::ToolCall {
                    tool_call_id,
                    function,
                } if !answered.contains(tool_call_id.as_str()) => {
                    Some((tool_call_id.as_str(), function))
                }
                _ => None,
            })
            .collect()
    }

    /// The registry entries (`kernel id -> (thread, model id)`) for the calls
    /// of thread `id` that no result answers, recovered after the session
    /// that proposed them is gone.
    ///
    /// The kernel names a call by an id it minted, and only the registry
    /// knows the model's id for it; a machine's record of `proposed` calls
    /// outlives the session, so each is paired with the open call of the same
    /// function and arguments (the model may have written the name a connected
    /// server gives the function). A call whose arguments could not be read
    /// was proposed with none (`null`), and is paired with one that cannot be
    /// read. Two identical calls pair in either order, which is
    /// indistinguishable to everyone.
    #[must_use]
    pub fn recover_open_calls<'a>(
        &self,
        id: &str,
        proposed: impl IntoIterator<Item = &'a ProposedToolCall>,
    ) -> HashMap<ToolCallId, (ThreadId, String)> {
        let mut open = self.open_calls(id);
        let mut recovered = HashMap::new();
        for call in proposed {
            let found = open.iter().position(|(_, function)| {
                names_tool(&function.name, &call.name)
                    && read_arguments(&function.arguments).unwrap_or_default() == call.args
            });
            if let Some(found) = found {
                let (model_id, _) = open.swap_remove(found);
                recovered.insert(call.call_id, (id.to_string(), model_id.to_string()));
            }
        }
        recovered
    }

    /// The name the model wrote for the call it identified as `call_id` in
    /// thread `id`, which can be a server's own name for the tool that ran.
    #[must_use]
    pub fn written_name(&self, id: &str, call_id: &str) -> Option<&str> {
        Some(self.written_call(id, call_id)?.name.as_str())
    }

    /// The call the model identified as `call_id` in thread `id`, as it wrote
    /// it.
    #[must_use]
    pub fn written_call(&self, id: &str, call_id: &str) -> Option<&sven_model::FunctionCall> {
        self.threads
            .get(id)?
            .iter()
            .rev()
            .find_map(|m| match &m.content {
                MessageContent::ToolCall {
                    tool_call_id,
                    function,
                } if tool_call_id == call_id => Some(function),
                _ => None,
            })
    }
}

/// Whether `written`, a name in the conversation, can be what the proposed
/// tool `tool` was called by: its name, or the part of it a connected server
/// gave it. The server need not be connected to tell.
fn names_tool(written: &str, tool: &str) -> bool {
    let sayable: String = written
        .chars()
        .map(|c| match c {
            '_' | '-' => c,
            c if c.is_ascii_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    written == tool
        || tool
            .strip_suffix(&sayable)
            .is_some_and(|server| server.len() > 1 && server.ends_with('-'))
}
