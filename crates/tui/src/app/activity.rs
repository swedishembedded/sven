// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The session's subagents: their session entries, the updates they stream,
//! and the tokens each used, for its call's row in the chat. The work view
//! lists them and opens their sessions (SL-SPEC-012 AGT-1, AGT-2).
//!
//! Swedish Embedded AB implements solutions for supervising parallel
//! autonomous agents for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::{collections::HashMap, sync::Arc, time::Instant};

use chrono::Utc;
use sven_frontend::SubagentActivity;
use sven_model::Message;
use sven_session_store::{ChatStatus, SessionId};
use sven_tool_api::events::SubagentUpdate;
use tokio::sync::Mutex;

use crate::ui::FocusPane;
use crate::{
    app::{chat_state::ChatState, session_manager::SessionEntry, App},
    chat::segment::ChatSegment,
};

impl SessionEntry {
    /// A session entry for a subagent task, a child of `parent_id`.
    pub fn new_subagent(
        title: impl Into<String>,
        parent_id: SessionId,
        buffer_handle: Option<String>,
        prompt: String,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: SessionId::new(),
            parent_id: Some(parent_id),
            title: title.into(),
            status: ChatStatus::Active,
            labels: Vec::new(),
            origin: Some("terminal".to_string()),
            session_path: None,
            is_legacy: false,
            legacy_path: None,
            created_at: now,
            updated_at: now,
            stored_chat: None,
            copied_context_steps: Vec::new(),
            stored_input_buffer: None,
            stored_input_cursor: None,
            stored_input_attachments: None,
            stored_queue: None,
            session_state: None,
            buffer_handle,
            initial_prompt: Some(prompt),
            // The delegating agent gives every turn of a subagent.
            user_origins: vec![None],
            later_origin: None,
            agent_tx: None,
            agent_cancel: Arc::new(Mutex::new(None)),
            busy: false,
            current_tool: None,
            context_pct: 0,
            total_context_tokens: 0,
            total_context_pct: 0,
            total_output_tokens: 0,
            total_cost_usd: 0.0,
            cache_hit_pct: 0,
            activity: None,
            goal: None,
            workspace_revision: None,
        }
    }

    /// Fold one update from this subagent, received at `now`: into its
    /// transcript, its busy state and its activity.
    pub fn apply_subagent_update(&mut self, update: &SubagentUpdate, now: Instant) {
        let prompt = self.initial_prompt.clone();
        let chat = self.stored_chat.get_or_insert_with(|| {
            // The transcript opens with what the subagent was asked.
            let mut chat = ChatState::new();
            if let Some(prompt) = prompt {
                chat.push_segment(ChatSegment::Message(Message::user(&prompt)));
            }
            chat
        });
        super::agent_events::apply_subagent_update(chat, update);
        if let Some(activity) = &mut self.activity {
            activity.apply(update, now);
        }
        match update {
            SubagentUpdate::ToolCallStarted { name, .. } => {
                self.busy = true;
                self.current_tool = Some(name.clone());
            }
            SubagentUpdate::ToolCallFinished { .. } => self.current_tool = None,
            SubagentUpdate::Finished { .. } => {
                self.busy = false;
                self.current_tool = None;
                self.status = ChatStatus::Completed;
            }
            SubagentUpdate::Failed { .. } => {
                self.busy = false;
                self.current_tool = None;
            }
            SubagentUpdate::TokenUsage { cost_usd } => self.total_cost_usd += cost_usd,
            _ => {}
        }
    }
}

impl App {
    /// The subagents of the session being viewed - or, while one of them is
    /// viewed, of its parent - that were started in this process, oldest
    /// first.
    pub(crate) fn subagents(&self) -> Vec<(&SessionId, &SubagentActivity)> {
        let active = &self.sessions.active_id;
        let root = self
            .sessions
            .get(active)
            .and_then(|e| e.parent_id.as_ref())
            .unwrap_or(active);
        self.sessions
            .children
            .get(root)
            .into_iter()
            .flatten()
            .filter_map(|id| {
                let entry = self.sessions.get(id)?;
                Some((&entry.id, entry.activity.as_ref()?))
            })
            .collect()
    }

    /// The tokens each listed subagent used, by the id of the tool call that
    /// started it - for that call's row in the chat.
    pub(crate) fn agent_tokens_by_call(&self) -> HashMap<String, u64> {
        self.subagents()
            .into_iter()
            .map(|(_, a)| (a.call_id.clone(), a.total_tokens()))
            .collect()
    }

    /// `Ctrl+w j` / `Ctrl+w k` in the chat: move focus to its next part
    /// down (or up) - the transcript, the queue panel, the input. At either
    /// end focus stays, and the window system moves to the next pane
    /// (SL-SPEC-012 FOC-3).
    pub(crate) fn focus_neighbour_pane(&mut self, down: bool) {
        let mut panes = vec![FocusPane::Chat];
        if !self.queue.messages.is_empty() {
            panes.push(FocusPane::Queue);
        }
        panes.push(FocusPane::Input);
        let at = panes.iter().position(|p| *p == self.ui.focus).unwrap_or(0);
        let to = if down {
            (at + 1).min(panes.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        match panes[to] {
            FocusPane::Queue if self.queue.selected.is_none() => self.queue.selected = Some(0),
            FocusPane::Chat if self.ui.focus != FocusPane::Chat => self.recompute_focused_segment(),
            _ => {}
        }
        self.ui.focus = panes[to];
    }
}
