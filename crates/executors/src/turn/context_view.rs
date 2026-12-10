// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping agent context small
// without losing evidence for its clients. If your team needs expertise in
// agent context management then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The tools and the context view a turn request carries.
//!
//! A demoted result is a reference, so a request that carries one must also
//! offer the tool that expands it. The two are decided together: when the view
//! demotes anything the expansion tool is loaded into the session, and when the
//! request cannot offer it (a state that names its own tools, `--no-tools`) the
//! view is dropped and the history is sent as it is.

use sven_chunks::EXPAND_TOOL_NAME;
use sven_model::Message;
use sven_tool_registry::{MentionedTools, OfferedTools, ToolOffer};
use sven_vocab::{ContextView, TurnRequest};

use super::TurnExecutor;

/// The messages to send and the record of how they were assembled.
pub(super) type View = (Vec<Message>, ContextView);

/// What a request carries: its tools, and its context when that is not the
/// history itself.
pub(super) struct Planned {
    pub offered: OfferedTools,
    pub view: Option<View>,
    /// Tools to load into the session before the request goes out.
    pub activate: Vec<String>,
}

impl TurnExecutor {
    /// The tools and the context view of `req`, decided together.
    pub(super) fn plan_request(&mut self, req: &TurnRequest, history: &[Message]) -> Planned {
        let mut view = self.assemble_view(history);
        let demotes = view.as_ref().is_some_and(|(_, r)| r.demoted > 0);
        let offer = |tools: &Self, active: &[String]| {
            if tools.no_tools {
                OfferedTools::default()
            } else {
                tools.tools.offer(&ToolOffer {
                    names: &req.tools,
                    all_tools_mode: &req.all_tools_mode,
                    active,
                })
            }
        };

        let mut activate = Vec::new();
        let mut active = req.active_tools.clone();
        // What the person named is loaded as if they had loaded it: the tools
        // there are now, appended to the session's loaded tools after the ones
        // already there, so the list the provider cached stays a prefix. The
        // mention is spent here; tools a server adds later need a new one. A
        // state that names its own tools is offered exactly those, and spends
        // the mention without loading it, so it cannot surface in a later turn.
        let prefixes = self
            .mentions
            .as_ref()
            .map(MentionedTools::take)
            .unwrap_or_default();
        if !self.no_tools && req.tools.is_empty() {
            // The person's message ranks an app's tools when it has more
            // than a request can carry: the newest user text there is.
            let request = history
                .iter()
                .rev()
                .filter(|m| m.role == sven_model::Role::User)
                .find_map(Message::as_text)
                .unwrap_or_default();
            for name in self
                .tools
                .mention_activations(&prefixes, &req.all_tools_mode, request)
            {
                if !active.contains(&name) {
                    active.push(name.clone());
                    activate.push(name);
                }
            }
        }
        self.tools.note_loaded(&active);
        let with_mentions = (active.clone(), activate.clone());
        if demotes && !active.iter().any(|n| n == EXPAND_TOOL_NAME) {
            active.push(EXPAND_TOOL_NAME.to_string());
            activate.push(EXPAND_TOOL_NAME.to_string());
        }
        let mut offered = offer(self, &active);
        if demotes && !offers_expansion(&offered) {
            view = None;
            (active, activate) = with_mentions;
            offered = offer(self, &active);
        }
        Planned {
            offered,
            view,
            activate,
        }
    }

    /// The view of `history` once it changed (after a compaction). Dropped
    /// when `expandable` is false.
    pub(super) fn reassemble_view(
        &mut self,
        history: &[Message],
        expandable: bool,
    ) -> Option<View> {
        let view = self.assemble_view(history)?;
        (expandable || view.1.demoted == 0).then_some(view)
    }

    /// Note that `view` went out with a request.
    pub(super) fn mark_view_sent(&mut self, view: &ContextView) {
        if let Some(assembler) = self.context.as_mut() {
            assembler.mark_sent(view);
        }
    }

    fn assemble_view(&mut self, history: &[Message]) -> Option<View> {
        let assembler = self.context.as_mut()?;
        let Some(cache) = &self.cache_ctx else {
            return Some(assembler.assemble(history.to_vec()));
        };
        let assembled = assembler.assemble_with(history.to_vec(), cache);
        self.rebuilds.extend(assembled.rebuilds);
        Some((assembled.messages, assembled.view))
    }
}

/// Whether `offered` carries the expansion tool's definition.
pub(super) fn offers_expansion(offered: &OfferedTools) -> bool {
    offered.schemas.iter().any(|s| s.name == EXPAND_TOOL_NAME)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use serde_json::{json, Value};
    use sven_tool_registry::{
        ApprovalPolicy, Disclosure, Tool, ToolCall, ToolCapability, ToolOutput, ToolRegistry,
        DISCOVERY_TOOL,
    };

    use super::*;
    use crate::ThreadStore;

    struct Named(&'static str, bool);

    #[async_trait]
    impl Tool for Named {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            "A tool."
        }
        fn parameters_schema(&self) -> Value {
            json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        fn is_mcp(&self) -> bool {
            self.1
        }
        fn kernel_capability(&self) -> ToolCapability {
            ToolCapability::NetworkAccess
        }
        async fn execute(&self, call: &ToolCall) -> ToolOutput {
            ToolOutput::ok(&call.id, "ran")
        }
    }

    fn executor(mentioned: &MentionedTools) -> TurnExecutor {
        let mut registry = ToolRegistry::new();
        registry.register(Named(DISCOVERY_TOOL, false));
        registry.register(Named("shell", false));
        registry.register(Named("connectors-notes_main__get_note", true));
        registry.set_disclosure(Disclosure::Deferred);
        TurnExecutor::new(
            Arc::new(sven_model_mock::MockProvider),
            None,
            Arc::new(registry),
            Arc::new(Mutex::new(ThreadStore::new())),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            Arc::new(tokio::sync::Mutex::new(None)),
        )
        .with_mentions(Some(mentioned.clone()))
    }

    fn request(tools: &[&str]) -> TurnRequest {
        TurnRequest {
            tools: tools.iter().map(|t| (*t).to_string()).collect(),
            all_tools_mode: "agent".into(),
            ..TurnRequest::default()
        }
    }

    /// A mention is acted on at the turn it was made in. A state that names
    /// its own tools is offered exactly those, and the mention is spent
    /// there too: it must not load the app's tools into a later, unrelated
    /// turn.
    #[test]
    fn a_mention_is_spent_by_a_turn_whose_state_names_its_own_tools() {
        let mentioned = MentionedTools::default();
        let mut turn = executor(&mentioned);
        mentioned.add(["connectors-notes_main__"]);

        let named = turn.plan_request(&request(&["shell"]), &[]);
        assert!(named.activate.is_empty(), "{:?}", named.activate);

        let later = turn.plan_request(&request(&[]), &[]);
        assert!(
            later.activate.is_empty(),
            "the mention leaked into a later turn: {:?}",
            later.activate
        );
    }
}
