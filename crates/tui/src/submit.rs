// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Unified user-input submission path - documentation and integration tests.
//!
//! # Message Lifecycle
//!
//! The journey from "user presses Enter" to "agent receives a message with the
//! correct model configured" passes through the following steps:
//!
//! **Step 1** - `handle_term_event` / `Action::Submit`
//!   (`app.rs` → `dispatch()`)
//!   Takes the trimmed input buffer and calls `App::submit_user_input()`.
//!
//! **Step 2** - `App::submit_user_input()`
//!   Reads slash commands through `sven_frontend::slash::interpret` (staging
//!   model/mode overrides into `SessionState`) or falls through to the
//!   plain-text path.
//!   For `Action::SubmitBufferToAgent`, slash commands are handled by
//!   `App::submit_nvim_command()` (immediate apply, no staging).
//!
//! **Step 3** - `App::enqueue_or_send_text()`
//!   Calls `SessionState::consume_staged()` which promotes the staged model to
//!   `model_display` (status bar reflects switch immediately) and returns
//!   `(model_cfg, mode)` for the `QueuedMessage`.
//!
//! **Step 4** - `QueuedMessage` construction
//!   The staged model config is converted to `"{provider}/{name}"` string for
//!   the `model_override` field.
//!   If the agent is busy, the message is pushed to `App::queue.messages`.
//!   If the agent is idle, `App::send_resubmit_to_agent()` is called directly.
//!
//! **Step 5** - `App::send_resubmit_to_agent()`
//!   Sends `AgentRequest::Resubmit { messages, new_user_content, model_override,
//!   mode_override }` to the background agent task via `agent.tx`.
//!
//! **Step 6** - `agent_task` loop
//!   Receives `AgentRequest::Resubmit`.  Resolves `model_override` string to a
//!   `ModelConfig` then to a `Box<dyn ModelProvider>` and calls `agent.set_model()`.
//!
//! **Step 7** - `agent.replace_history_and_submit()`
//!   Replaces the agent's conversation history, appends the new user message,
//!   and runs the agentic loop.

use std::sync::Arc;

use sven_frontend::commands::builtin::model::unavailable_model;
use sven_frontend::slash::{interpret, SlashAction};
use sven_model::Message;
use sven_vocab::AgentMode;

use crate::app::view_host::Answer;
use crate::ui::FocusPane;
use crate::{
    agent::AgentRequest,
    app::{App, ModelDirective, QueuedMessage},
    chat::segment::{messages_for_resubmit, ChatSegment},
    commands::ImmediateAction,
};

impl App {
    /// The interaction model of `session`, started on its first use.
    pub(crate) fn model_of(
        &mut self,
        session: &sven_session_store::SessionId,
    ) -> &mut sven_interaction::Model {
        self.models
            .entry(session.clone())
            .or_insert_with(|| sven_interaction::Model::main(sven_interaction::Source::Events))
    }

    /// The active session's snapshot, when it has a model yet.
    pub(crate) fn active_snapshot(&self) -> Option<&sven_interaction::Snapshot> {
        self.models
            .get(&self.sessions.active_id)
            .map(sven_interaction::Model::snapshot)
    }

    /// Show `text` in the pager, a line per line: a notice for the person to
    /// read (and copy from) rather than a message to the agent.
    pub(crate) fn show_notice(&mut self, text: &str) {
        self.show_link_notice(&crate::app::Notice {
            text: text.to_string(),
            copy: None,
        });
    }

    /// [`Self::show_notice`] for a notice that carries a link to copy.
    pub(crate) fn show_link_notice(&mut self, notice: &crate::app::Notice) {
        use crate::markdown::StyledLines;
        use crate::pager::PagerOverlay;
        let lines = StyledLines::from(
            notice
                .text
                .lines()
                .map(|l| ratatui::text::Line::from(l.to_string()))
                .collect::<Vec<_>>(),
        );
        let pager = PagerOverlay::new(lines);
        self.open_with(crate::views::viewer::ViewerView::document(
            match &notice.copy {
                Some(text) => pager.with_copy_text(text.clone()),
                None => pager,
            },
        ));
    }

    // ── Submit path ───────────────────────────────────────────────────────────

    /// Sends what the input box holds (Enter, or a completed slash command):
    /// its attachments' lines and the typed text, which goes into history.
    pub(crate) fn submit_the_box(&mut self) -> bool {
        // Items of the service are read first; the message goes when they are (ATT-5).
        if self.read_references_first() {
            return false;
        }
        let pastes = crate::app::input_state::pastes_dir();
        match self.input.take_message(&pastes) {
            Ok(Some((full, typed))) => {
                self.input.push_history(&typed);
                self.submit_user_input(&full)
            }
            Ok(None) => false,
            Err(e) => {
                self.ui.push_toast(crate::ui::toast::Toast::error(format!(
                    "Could not keep the long message as a file in {}: {e}",
                    pastes.display()
                )));
                false
            }
        }
    }

    /// Process user input text: carry out a slash command, or send it as a
    /// message. A line that names no command is dropped.
    pub(crate) fn submit_user_input(&mut self, text: &str) -> bool {
        if !text.starts_with('/') {
            return self.enqueue_or_send_text(text);
        }
        let Some(slash) = interpret(text, &[&self.command_registry]) else {
            return false;
        };
        match slash.action {
            SlashAction::Act(action) => self.act(action),
            SlashAction::Send { text, model, mode } => {
                self.stage(model, mode);
                self.enqueue_or_send_text(&text)
            }
            SlashAction::Switch { model, mode } => {
                self.stage(model, mode);
                false
            }
            SlashAction::Nothing => false,
        }
    }

    /// Carries out what a command asked of the terminal; `true` to quit.
    fn act(&mut self, action: ImmediateAction) -> bool {
        match action {
            ImmediateAction::Quit => return true,
            ImmediateAction::Abort => {
                self.queue.abort_pending = true;
                self.send_abort_signal();
            }
            ImmediateAction::ClearChat => {
                self.models.remove(&self.sessions.active_id);
                self.chat.set_segments(Vec::new());
                self.chat.tool_args.clear();
                self.save_history_async();
                self.rerender_chat();
            }
            ImmediateAction::Compact => self.compact_conversation(),
            ImmediateAction::NewConversation => self.new_session(),
            ImmediateAction::NewConversationOn { place } => self.new_conversation_on(place),
            ImmediateAction::RefreshSkills => {
                // Re-apply MCP config diff so changed/added/removed servers
                // are updated without disrupting unchanged connections.
                if let Some(ref mgr) = self.mcp_manager {
                    let new_mcp_cfg = self.config.mcp_servers.clone();
                    let mgr = Arc::clone(mgr);
                    tokio::spawn(async move {
                        mgr.update_config(new_mcp_cfg).await;
                    });
                }
                // A new generation: the definitions found again, the skills
                // and agents of the session and the commands (SL-SPEC-011
                // RES-10).
                self.rebuild_commands();
                self.ui.push_toast(crate::ui::toast::Toast::info(
                    "Commands, skills and agents refreshed",
                ));
            }
            ImmediateAction::OpenSessionPicker => self.open_view("library"),
            ImmediateAction::OpenAttachPicker => self.open_attach_picker(),
            ImmediateAction::OpenModelPicker => self.open_model_picker(),
            ImmediateAction::Goal(command) => self.goal_command(command),
            ImmediateAction::ShowGoal => self.show_goal(),
            ImmediateAction::Report { note } => self.report(note),
            ImmediateAction::Share => self.share(),
            ImmediateAction::Notice { text } => self.show_notice(&text),
            ImmediateAction::SetThinkingBudget(budget) => {
                // Process-wide and immediate - no session rebuild
                // needed (unlike `/model`): the very next turn on
                // any session/subagent in this process observes it.
                sven_turn::set_thinking_budget_override(budget);
                self.ui
                    .push_toast(crate::ui::toast::Toast::info(match budget {
                        Some(_) => "Thinking-loop watchdog override set".to_string(),
                        None => "Thinking-loop watchdog override cleared".to_string(),
                    }));
            }
            ImmediateAction::Mcp { server, action } => self.mcp_action(server, action),
            ImmediateAction::McpAdd {
                server,
                target,
                local,
            } => match (&self.mcp_manager, &self.toast_tx, &self.notice_tx) {
                (Some(mgr), Some(toast_tx), Some(notice_tx)) => {
                    let (mgr, toast_tx, notice_tx) =
                        (Arc::clone(mgr), toast_tx.clone(), notice_tx.clone());
                    tokio::spawn(async move {
                        crate::mcp_add::add_mcp_server(
                            &mgr, &toast_tx, &notice_tx, &server, &target, local,
                        )
                        .await;
                    });
                }
                _ => self.mcp_unavailable(),
            },
            ImmediateAction::OpenInspector { kind } => self.open_inspector(kind),
        }
        false
    }

    /// `/mcp auth|logout|enable|disable|remove <server>`.
    fn mcp_action(&mut self, server: String, action: crate::commands::McpAction) {
        let (Some(mgr), Some(toast_tx)) = (&self.mcp_manager, &self.toast_tx) else {
            return self.mcp_unavailable();
        };
        let (mgr, toast_tx) = (Arc::clone(mgr), toast_tx.clone());
        // The manager's own events report progress (the sign-in link, the
        // connection); this says how the request itself ended.
        tokio::spawn(async move {
            use crate::commands::McpAction;
            use crate::ui::toast::Toast;
            let (done, outcome) = match action {
                McpAction::SignIn => ("signed in", mgr.authenticate(&server).await),
                McpAction::SignOut => ("signed out", mgr.sign_out(&server).await),
                McpAction::Enable => ("enabled", mgr.set_enabled(&server, true).await),
                McpAction::Disable => ("disabled", mgr.set_enabled(&server, false).await),
                McpAction::Remove => {
                    let removed = sven_mcp_client::config_edit::remove(
                        sven_config::scope::Scope::User,
                        &server,
                    );
                    if removed.is_ok() {
                        mgr.remove_server(&server).await;
                    }
                    ("removed", removed.map(|_| ()))
                }
            };
            let toast = match outcome {
                Ok(()) => Toast::success(format!("MCP server '{server}' {done}")),
                Err(e) => Toast::error(format!("MCP server '{server}': {e:#}")),
            };
            let _ = toast_tx.send(toast).await;
        });
    }

    fn mcp_unavailable(&mut self) {
        self.ui.push_toast(crate::ui::toast::Toast::error(
            "MCP servers are not available: the session has not started yet",
        ));
    }

    /// `/skills`, `/subagents`, `/peers`, `/context`, `/tools`, `/mcp`.
    fn open_inspector(&mut self, kind: crate::ui::InspectorKind) {
        use crate::ui::{InspectorKind, InspectorOverlay};
        let ascii = self.ascii();
        let skills = self.shared_skills.get();
        let agents = self.shared_agents.get();
        let buffer_store = std::sync::Arc::clone(&self.buffer_store);
        let project_root = sven_workspace::find_project_root().ok();
        let inspector = match kind {
            InspectorKind::Skills => InspectorOverlay::for_skills(&skills, ascii),
            InspectorKind::Subagents => InspectorOverlay::for_subagents(&agents, ascii),
            InspectorKind::Peers => InspectorOverlay::for_peers(&agents, Some(buffer_store), ascii),
            InspectorKind::Context => {
                let registered = self.shared_tools.get();
                let usage = sven_frontend::ContextUsage::compute(&sven_frontend::ContextInputs {
                    model: &self.session.model_display,
                    window: u32::try_from(self.agent.max_tokens).unwrap_or(u32::MAX),
                    budget: self.agent.context_budget,
                    breakdown: self.agent.last_breakdown.as_ref(),
                    registered_tools: &registered,
                    skill_count: skills.len(),
                });
                InspectorOverlay::for_context(
                    &usage,
                    project_root.as_deref(),
                    Some(buffer_store),
                    ascii,
                )
            }
            InspectorKind::Tools => {
                let tools = self.shared_tools.get().to_vec();
                InspectorOverlay::for_tools(&tools, ascii)
            }
            InspectorKind::Mcp => {
                // The manager answers off the drawing task; the inspector
                // opens when its answer arrives (`open_mcp_inspector`).
                match self.mcp_manager.clone() {
                    Some(mgr) => {
                        self.background.spawn_async(async move {
                            Answer::McpStatuses(mgr.server_statuses().await)
                        });
                        return;
                    }
                    None => InspectorOverlay::for_mcp(&[], ascii),
                }
            }
        };
        self.open_with(crate::views::viewer::ViewerView::inspector(inspector));
    }

    /// The MCP inspector, opened with the servers' statuses.
    pub(crate) fn open_mcp_inspector(&mut self, statuses: &[sven_mcp_client::ServerStatusSummary]) {
        let inspector = crate::ui::InspectorOverlay::for_mcp(statuses, self.ascii());
        self.open_with(crate::views::viewer::ViewerView::inspector(inspector));
    }

    /// `model` (resolved against the configuration) and `mode` for the next
    /// message; a model that cannot be used is said, not staged.
    fn stage(&mut self, model: Option<String>, mode: Option<AgentMode>) {
        if let Some(model) = model.and_then(|spec| self.usable_model(&spec)) {
            self.session.stage_model(model);
        }
        if let Some(mode) = mode {
            self.session.stage_mode(mode);
        }
    }

    /// The model `spec` names, or `None` with the reason in the notice.
    fn usable_model(&mut self, spec: &str) -> Option<sven_model_drivers::ModelConfig> {
        let resolved = self.config.resolve_model(spec);
        match unavailable_model(&resolved) {
            Some(why) => {
                self.agent.notice = Some(format!("error: {why}"));
                None
            }
            None => Some(resolved),
        }
    }

    /// Consume staged overrides and either enqueue or send `text` to the agent.
    pub(crate) fn enqueue_or_send_text(&mut self, text: &str) -> bool {
        self.chat.auto_scroll = true;
        let (staged_model, staged_mode) = self.session.consume_staged();
        let qm = QueuedMessage {
            content: text.to_string(),
            model_transition: staged_model.map(|c| ModelDirective::SwitchTo(Box::new(c))),
            mode_transition: staged_mode,
        };
        if self.nvim.bridge.is_some() && !self.must_queue() {
            // The buffer may have been edited in Neovim: it is read first,
            // and the message goes on when the answer arrives.
            self.nvim.sending.push_back(qm);
            self.nvim_read_buffer(crate::app::nvim_worker::BufferRead::Send);
        } else {
            self.enqueue_or_send(qm);
        }
        false
    }

    /// Whether a message waits in the queue: the agent is busy, a stop is
    /// pending, or the conversation is still being read (it goes when the
    /// read answers).
    fn must_queue(&self) -> bool {
        self.agent.busy || self.queue.abort_pending || self.loading_conversation()
    }

    /// Queues `qm` when it must wait (see [`Self::must_queue`]), otherwise
    /// adds it to the conversation and sends it.
    pub(crate) fn enqueue_or_send(&mut self, qm: QueuedMessage) {
        if self.must_queue() {
            self.queue.messages.push_back(qm);
            self.queue.selected = Some(self.queue.messages.len() - 1);
        } else {
            let history = messages_for_resubmit(self.chat.segments());
            self.chat
                .push_segment(ChatSegment::Message(Message::user(&qm.content)));
            self.save_history_async();
            self.rerender_chat();
            self.scroll_to_bottom();
            self.send_resubmit_to_agent(history, qm);
        }
    }

    /// Handle a slash command from the Neovim buffer: a model or mode applies
    /// at once (no staging), `/quit` quits, and nothing else is carried out.
    pub(crate) fn submit_nvim_command(&mut self, text: &str) -> bool {
        let Some(slash) = interpret(text, &[&self.command_registry]) else {
            return false;
        };
        match slash.action {
            SlashAction::Act(ImmediateAction::Quit) => return true,
            SlashAction::Send { model, mode, .. } | SlashAction::Switch { model, mode } => {
                if let Some(model) = model.and_then(|spec| self.usable_model(&spec)) {
                    self.session.apply_model(model);
                }
                if let Some(mode) = mode {
                    self.session.apply_mode(mode);
                }
            }
            SlashAction::Act(_) | SlashAction::Nothing => {}
        }
        false
    }

    /// `/compact`: ask the agent to summarise the conversation now. The
    /// answer is a `ContextCompacted` segment holding the summary, then
    /// `TurnComplete`, which ends the busy state set here. A running turn is
    /// not interrupted: the person is told instead.
    fn compact_conversation(&mut self) {
        if self.agent.busy {
            self.agent.notice =
                Some("warning: cannot compact now: a turn is running; /abort it or wait".into());
            return;
        }
        let Some(tx) = &self.agent.tx else {
            return;
        };
        if self.agent.outbox.send(tx, AgentRequest::Compact).is_ok() {
            self.agent.busy = true;
        } else {
            self.agent.notice = Some("warning: the agent session has stopped".into());
        }
    }

    pub(crate) fn send_to_agent(&mut self, qm: QueuedMessage) {
        let active = self.sessions.active_id.clone();
        self.model_of(&active).sent(None, &qm.content);
        if let Some(tx) = &self.agent.tx {
            let model_override = qm.model_transition.map(ModelDirective::into_model_config);
            let mode_override = qm.mode_transition;
            let send_result = self.agent.outbox.send(
                tx,
                AgentRequest::Submit {
                    content: qm.content.clone(),
                    model_override,
                    mode_override,
                },
            );
            if send_result.is_err() {
                tracing::warn!(
                    "send_to_agent: agent channel closed; kernel session may have exited"
                );
                self.chat
                    .push_segment(crate::chat::segment::ChatSegment::Error(
                        "Agent session has stopped - check the error above for details.\n\
                     Verify your model config (provider / base_url) and restart sven."
                            .into(),
                    ));
                self.rerender_chat();
                return;
            }
            self.agent.busy = true;
            // First message in chat: request LLM-generated title (local agent only).
            if self.chat.segments().len() == 1
                && (self.chat_title == "New chat" || self.chat_title.is_empty())
            {
                if let Some(tx) = &self.agent.tx {
                    let _ = self.agent.outbox.send(
                        tx,
                        AgentRequest::GenerateTitle {
                            user_text: qm.content,
                        },
                    );
                }
            }
        }
    }

    pub(crate) fn send_resubmit_to_agent(&mut self, messages: Vec<Message>, qm: QueuedMessage) {
        if let Some(tx) = &self.agent.tx {
            let model_override = qm.model_transition.map(ModelDirective::into_model_config);
            let mode_override = qm.mode_transition;
            let is_first_message = messages.is_empty()
                && (self.chat_title == "New chat" || self.chat_title.is_empty());
            let send_result = self.agent.outbox.send(
                tx,
                AgentRequest::Resubmit {
                    messages,
                    new_user_content: qm.content.clone(),
                    model_override,
                    mode_override,
                },
            );
            if send_result.is_err() {
                // The kernel session exited (e.g. model config error at startup).
                // Surface the failure as an error segment so the user sees it
                // instead of a silent endless spinner.
                tracing::warn!(
                    "send_resubmit_to_agent: agent channel closed; kernel session may have exited"
                );
                self.chat
                    .push_segment(crate::chat::segment::ChatSegment::Error(
                        "Agent session has stopped - check the error above for details.\n\
                     Verify your model config (provider / base_url) and restart sven."
                            .into(),
                    ));
                self.rerender_chat();
                return;
            }
            self.agent.busy = true;
            if is_first_message {
                if let Some(tx) = &self.agent.tx {
                    let _ = self.agent.outbox.send(
                        tx,
                        AgentRequest::GenerateTitle {
                            user_text: qm.content,
                        },
                    );
                }
            }
        }
    }

    /// If the agent is currently idle and there are queued messages waiting,
    /// send them as its next turn.
    pub(crate) fn try_dequeue_next(&mut self) {
        if !self.agent.busy {
            self.deliver_queued(false);
        }
    }

    /// The turn just ended: what it never took of the steering sent to it
    /// goes first in the queue (held with the rest after a stop), and unless
    /// the person stopped it, the queue is the next turn, as one message.
    /// `resubmit` sends it with the chat's history (after an abort the
    /// session's own may lack the partial answer).
    pub(crate) fn after_turn(&mut self, resubmit: bool) {
        let untaken = std::mem::take(&mut self.agent.steering);
        for message in untaken.into_iter().rev() {
            self.queue.messages.push_front(message);
        }
        self.deliver_queued(resubmit);
    }

    /// Sends the queue's next turn: everything waiting, as one message
    /// ([`sven_frontend::queue::QueueState::take_turn`]). Nothing while a queued
    /// message is being edited or after the person stopped the agent.
    fn deliver_queued(&mut self, resubmit: bool) {
        if self.edit.queue_index.is_some() || self.queue.abort_pending {
            return;
        }
        let Some(next) = self.queue.take_turn() else {
            return;
        };
        if self.queue.messages.is_empty() && self.ui.focus == FocusPane::Queue {
            self.ui.focus = FocusPane::Input;
        }
        let history = resubmit.then(|| messages_for_resubmit(self.chat.segments()));
        self.chat
            .push_segment(ChatSegment::Message(Message::user(&next.content)));
        self.save_history_async();
        self.rerender_chat();
        self.chat.auto_scroll = true;
        self.scroll_to_bottom();
        match history {
            Some(history) => self.send_resubmit_to_agent(history, next),
            None => self.send_to_agent(next),
        }
    }

    /// The running turn took the steering messages sent to it: they are in
    /// the conversation from here, after what it said so far.
    pub(crate) fn steered(&mut self, delivered: String) {
        if !self.chat.streaming_buffer.is_empty() && !self.chat.streaming_is_thinking {
            let said = std::mem::take(&mut self.chat.streaming_buffer);
            self.chat
                .push_segment(ChatSegment::Message(Message::assistant(&said)));
        }
        self.chat.streaming_buffer.clear();
        let taken = std::mem::take(&mut self.agent.steering);
        let content = if taken.is_empty() {
            delivered
        } else {
            taken.iter().fold(String::new(), |all, m| {
                sven_frontend::queue::join_messages(&all, &m.content)
            })
        };
        self.chat
            .push_segment(ChatSegment::Message(Message::user(&content)));
        self.save_history_async();
        self.rerender_chat();
        self.chat.auto_scroll = true;
        self.scroll_to_bottom();
    }

    /// Signal the currently running agent turn to abort.
    ///
    /// Dropping the turn's cancel sender is the signal. The handle is taken
    /// at once when nobody holds it; when the agent's task holds it that
    /// instant, a task takes it as soon as it is free (RSP-2: the handler
    /// never waits for the lock).
    pub(crate) fn send_abort_signal(&self) {
        match self.agent.cancel.try_lock() {
            Ok(mut handle) => drop(handle.take()),
            Err(_) => {
                let cancel = self.agent.cancel.clone();
                tokio::spawn(async move { drop(cancel.lock().await.take()) });
            }
        }
    }

    /// Abort the in-flight agent turn, if any. Shared by every user-facing
    /// abort trigger (`Ctrl+C`, `Esc`, `/abort`) so they can never drift out
    /// of sync. No-op when the agent is idle.
    /// Stops the tool call started last, of those running (Ctrl+X): it is
    /// answered as cancelled and the turn goes on, unlike an interrupt.
    pub(crate) fn cancel_running_tool(&mut self) {
        use crate::ui::toast::Toast;
        // In a sub-agent's session the call is the sub-agent's latest still
        // running, stopped through the parent's agent, which runs it.
        let sub_agent_parent = self
            .sessions
            .get(&self.sessions.active_id)
            .filter(|entry| entry.buffer_handle.is_some())
            .and_then(|entry| entry.parent_id.clone());
        let (latest, tx) = match sub_agent_parent {
            Some(parent) => (
                self.chat.unanswered_tool_calls().pop(),
                self.sessions
                    .get(&parent)
                    .and_then(|entry| entry.agent_tx.clone()),
            ),
            None => (
                self.agent
                    .tool_start_times
                    .iter()
                    .max_by_key(|(_, started)| **started)
                    .map(|(id, _)| id.clone()),
                self.agent.tx.clone(),
            ),
        };
        let Some(call_id) = latest else {
            self.ui.push_toast(Toast::info("No tool call is running"));
            return;
        };
        let name = self
            .chat
            .tool_args
            .get(&call_id)
            .cloned()
            .unwrap_or_else(|| "the tool call".into());
        let sent = match tx {
            Some(tx) => self
                .agent
                .outbox
                .send(&tx, AgentRequest::CancelTool { call_id })
                .is_ok(),
            None => false,
        };
        self.ui.push_toast(if sent {
            Toast::info(format!("Stopping {name}"))
        } else {
            Toast::error("The agent is not running")
        });
    }

    pub(crate) fn interrupt_agent(&mut self) {
        if self.agent.busy {
            self.queue.abort_pending = true;
            self.send_abort_signal();
        }
    }

    /// Force-submit the queue item at `idx`.
    pub(crate) fn force_submit_queued_message(&mut self, idx: usize) {
        if idx >= self.queue.messages.len() {
            return;
        }
        let qm = match self.queue.messages.remove(idx) {
            Some(qm) => qm,
            None => return,
        };
        self.queue.selected = if self.queue.messages.is_empty() {
            None
        } else {
            Some(idx.min(self.queue.messages.len() - 1))
        };
        if self.queue.messages.is_empty() && self.ui.focus == FocusPane::Queue {
            self.ui.focus = FocusPane::Input;
        }

        if self.agent.busy && qm.model_transition.is_none() && qm.mode_transition.is_none() {
            // Steers the running turn at its next safe point instead of
            // stopping it.
            self.queue.abort_pending = false;
            let content = qm.content.clone();
            self.agent.steering.push(qm);
            if let Some(tx) = &self.agent.tx {
                let _ = self.agent.outbox.send(tx, AgentRequest::Steer { content });
            }
        } else if self.agent.busy {
            // A switch of model or mode cannot join a running turn: the turn
            // is stopped and the message is sent as the next one.
            self.queue.messages.push_front(qm);
            self.queue.selected = Some(0);
            self.queue.abort_pending = false;
            self.send_abort_signal();
        } else {
            self.queue.abort_pending = false;
            let history = messages_for_resubmit(self.chat.segments());
            self.chat
                .push_segment(ChatSegment::Message(Message::user(&qm.content)));
            self.save_history_async();
            self.rerender_chat();
            self.chat.auto_scroll = true;
            self.scroll_to_bottom();
            self.send_resubmit_to_agent(history, qm);
        }
    }
}

// ── Integration tests ─────────────────────────────────────────────────────────
//
// These tests exercise the full "user input → AgentRequest channel" path through
// the real App + SessionState machinery with a mock agent receiver.

#[cfg(test)]
mod submit_integration_tests {
    use sven_vocab::AgentMode;

    use crate::agent::AgentRequest;
    use crate::app::App;
    use crate::keys::Action;

    // ── Helpers ───────────────────────────────────────────────────────────────

    fn resubmit_content(req: &AgentRequest) -> &str {
        match req {
            AgentRequest::Resubmit {
                new_user_content, ..
            } => new_user_content,
            other => panic!("expected Resubmit, got {:?}", other),
        }
    }

    fn resubmit_model(req: &AgentRequest) -> Option<String> {
        match req {
            AgentRequest::Resubmit { model_override, .. } => model_override
                .as_ref()
                .map(|c| format!("{}/{}", c.provider, c.name)),
            other => panic!("expected Resubmit, got {:?}", other),
        }
    }

    fn resubmit_mode(req: &AgentRequest) -> Option<AgentMode> {
        match req {
            AgentRequest::Resubmit { mode_override, .. } => *mode_override,
            other => panic!("expected Resubmit, got {:?}", other),
        }
    }

    /// Receive the next `Resubmit` from the test channel. The real app sends an
    /// optional `GenerateTitle` immediately after the first `Resubmit` in a new
    /// chat; drain it so assertions on the channel stay unambiguous.
    fn recv_resubmit_for_test(rx: &mut tokio::sync::mpsc::Receiver<AgentRequest>) -> AgentRequest {
        loop {
            match rx.try_recv() {
                Ok(AgentRequest::GenerateTitle { .. }) => continue,
                Ok(req) => match req {
                    AgentRequest::Resubmit { .. } => {
                        match rx.try_recv() {
                            Ok(AgentRequest::GenerateTitle { .. }) => {}
                            Ok(other) => panic!(
                                "expected optional GenerateTitle after Resubmit, got {other:?}"
                            ),
                            Err(_) => {}
                        }
                        return req;
                    }
                    other => panic!("unexpected agent request in test: {other:?}"),
                },
                Err(_) => panic!("expected Resubmit, channel empty"),
            }
        }
    }

    // ── Tests ─────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn plain_message_reaches_agent() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("hello world");
        app.dispatch_action(Action::Submit);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_content(&req), "hello world");
        assert!(resubmit_model(&req).is_none(), "no model override expected");
        assert!(resubmit_mode(&req).is_none());
    }

    #[tokio::test]
    async fn model_command_then_message_sends_correct_model() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("/model openai/gpt-4o");
        app.dispatch_action(Action::Submit);

        app.inject_input("hello");
        app.dispatch_action(Action::Submit);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_content(&req), "hello");
        assert_eq!(resubmit_model(&req).as_deref(), Some("openai/gpt-4o"));
    }

    #[tokio::test]
    async fn model_override_consumed_after_first_message() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("/model openai/gpt-4o");
        app.dispatch_action(Action::Submit);

        app.inject_input("first");
        app.dispatch_action(Action::Submit);

        let first = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_model(&first).as_deref(), Some("openai/gpt-4o"));

        app.simulate_turn_complete();

        app.inject_input("second");
        app.dispatch_action(Action::Submit);

        let second = recv_resubmit_for_test(&mut rx);
        assert!(
            resubmit_model(&second).is_none(),
            "model override must not persist to second message"
        );
    }

    #[tokio::test]
    async fn mode_command_then_message_sends_correct_mode() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("/mode research");
        app.dispatch_action(Action::Submit);

        app.inject_input("hello");
        app.dispatch_action(Action::Submit);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_mode(&req), Some(AgentMode::Research));
    }

    #[tokio::test]
    async fn quit_command_returns_true() {
        let (mut app, _rx) = App::for_testing();
        app.inject_input("/quit");
        let quit = app.dispatch_action(Action::Submit);
        assert!(quit, "/quit must return true to terminate the event loop");
    }

    #[tokio::test]
    async fn unknown_command_sends_nothing() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("/doesnotexist foo");
        let quit = app.dispatch_action(Action::Submit);
        assert!(!quit);
        assert!(
            rx.try_recv().is_err(),
            "unknown command must not send to agent"
        );
    }

    #[tokio::test]
    async fn busy_agent_queues_messages() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        assert!(app.is_agent_busy(), "agent should be busy after first send");

        app.inject_input("second");
        app.dispatch_action(Action::Submit);

        assert_eq!(
            app.queued_len(),
            1,
            "second message should be queued while agent busy"
        );
        assert!(
            rx.try_recv().is_err(),
            "no second request should reach agent yet"
        );
    }

    #[tokio::test]
    async fn queued_message_retains_model_override() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        app.inject_input("/model anthropic/claude-opus-4-6");
        app.dispatch_action(Action::Submit);

        app.inject_input("second");
        app.dispatch_action(Action::Submit);

        assert_eq!(app.queued_len(), 1);
        assert_eq!(
            app.model_display(),
            "anthropic/claude-opus-4-6",
            "model_display should be promoted when override is consumed into queue"
        );
    }

    #[tokio::test]
    async fn edit_resubmit_applies_staged_model_override() {
        let (mut app, mut rx) = App::for_testing();

        let seg_idx = app.inject_chat_user_message("original message");

        app.inject_input("/model anthropic/claude-opus-4-6");
        app.dispatch_action(Action::Submit);
        assert!(
            rx.try_recv().is_err(),
            "/model alone must not send a request"
        );

        app.start_editing_segment(seg_idx, "edited message");
        app.dispatch_action(Action::EditMessageConfirm);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_content(&req), "edited message");
        assert_eq!(
            resubmit_model(&req).as_deref(),
            Some("anthropic/claude-opus-4-6"),
            "staged model must be forwarded to the agent on edit-resubmit"
        );
    }

    #[tokio::test]
    async fn edit_resubmit_without_staged_model_sends_no_override() {
        let (mut app, mut rx) = App::for_testing();

        let seg_idx = app.inject_chat_user_message("hello");
        app.start_editing_segment(seg_idx, "hello edited");
        app.dispatch_action(Action::EditMessageConfirm);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_content(&req), "hello edited");
        assert!(
            resubmit_model(&req).is_none(),
            "no staged model means no model override in resubmit"
        );
    }

    #[tokio::test]
    async fn edit_resubmit_applies_staged_mode_override() {
        let (mut app, mut rx) = App::for_testing();

        let seg_idx = app.inject_chat_user_message("do some research");

        app.inject_input("/mode research");
        app.dispatch_action(Action::Submit);
        assert!(
            rx.try_recv().is_err(),
            "/mode alone must not send a request"
        );

        app.start_editing_segment(seg_idx, "do some research - edited");
        app.dispatch_action(Action::EditMessageConfirm);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(
            resubmit_mode(&req),
            Some(AgentMode::Research),
            "staged mode must be forwarded to the agent on edit-resubmit"
        );
    }

    #[tokio::test]
    async fn empty_input_sends_nothing() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("   ");
        app.dispatch_action(Action::Submit);
        assert!(
            rx.try_recv().is_err(),
            "empty/whitespace input must not send to agent"
        );
    }

    #[tokio::test]
    async fn abort_command_sets_abort_pending_when_busy() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);
        assert!(app.is_agent_busy());

        app.inject_input("/abort");
        app.dispatch_action(Action::Submit);
        assert!(
            app.is_abort_pending(),
            "abort_pending must be set after /abort"
        );
    }

    #[tokio::test]
    async fn abort_pending_queues_new_messages_when_idle() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        app.simulate_aborted("partial response");
        app.inject_input("/abort");
        app.dispatch_action(Action::Submit);
        assert!(app.is_abort_pending());
        assert!(!app.is_agent_busy());

        app.inject_input("new message after abort");
        app.dispatch_action(Action::Submit);
        assert_eq!(
            app.queued_len(),
            1,
            "message should be queued when abort_pending"
        );
        assert!(
            rx.try_recv().is_err(),
            "message must not go to agent directly"
        );
    }

    #[tokio::test]
    async fn abort_pending_suppresses_auto_dequeue() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        app.inject_input("second");
        app.dispatch_action(Action::Submit);
        assert_eq!(app.queued_len(), 1, "second should be queued");

        app.simulate_aborted("");
        let _ = app.dispatch_action(Action::InterruptAgent);
        app.inject_input("/abort");
        app.dispatch_action(Action::Submit);
        assert!(app.is_abort_pending());

        assert_eq!(
            app.queued_len(),
            1,
            "queue should not have been drained while abort_pending"
        );
        assert!(
            rx.try_recv().is_err(),
            "no message should have been sent automatically"
        );
    }

    #[tokio::test]
    async fn esc_aborts_and_does_not_clear_input_when_agent_busy() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);
        assert!(app.is_agent_busy());

        // Text sitting in the box when the abort fires must survive - Esc
        // aborting a busy agent is not "clear the input box" in disguise.
        app.inject_input("unrelated draft");
        app.dispatch_action(Action::InputEscape);

        assert!(
            app.is_abort_pending(),
            "Esc must abort the in-flight turn when the agent is busy"
        );
        assert_eq!(
            app.input_buffer_for_test(),
            "unrelated draft",
            "Esc-to-abort must not clear the input box"
        );
    }

    #[tokio::test]
    async fn esc_clears_input_when_agent_idle() {
        let (mut app, _rx) = App::for_testing();
        assert!(!app.is_agent_busy());

        app.inject_input("some draft text");
        app.dispatch_action(Action::InputEscape);

        assert_eq!(
            app.input_buffer_for_test(),
            "",
            "Esc with an idle agent must clear the input box"
        );
        assert!(
            !app.is_abort_pending(),
            "Esc with an idle agent must not touch abort_pending"
        );
    }

    #[tokio::test]
    async fn force_submit_while_idle_sends_immediately() {
        let (mut app, mut rx) = App::for_testing();

        app.inject_input("first");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        app.inject_input("queued message");
        app.dispatch_action(Action::Submit);
        assert_eq!(app.queued_len(), 1);

        app.inject_input("/abort");
        app.dispatch_action(Action::Submit);
        app.simulate_aborted("");

        assert!(app.is_abort_pending());
        assert_eq!(app.queued_len(), 1);

        app.dispatch_action(Action::FocusQueue);
        app.dispatch_action(Action::ForceSubmitQueuedMessage);

        let req = recv_resubmit_for_test(&mut rx);
        assert_eq!(resubmit_content(&req), "queued message");
        assert_eq!(
            app.queued_len(),
            0,
            "queue should be empty after force-submit"
        );
    }

    fn user_texts(app: &App) -> Vec<String> {
        app.chat
            .segments()
            .iter()
            .filter_map(|segment| match segment {
                crate::chat::segment::ChatSegment::Message(m)
                    if m.role == sven_model::Role::User =>
                {
                    m.as_text().map(str::to_string)
                }
                _ => None,
            })
            .collect()
    }

    async fn event(app: &mut App, event: sven_vocab::SessionEvent) {
        let active = app.sessions.active_id.clone();
        app.handle_agent_event(active, event);
    }

    /// Ctrl+X stops the tool call started last, of those running, and only
    /// that one; with none running it says so and asks nothing.
    #[tokio::test]
    async fn ctrl_x_stops_the_tool_call_started_last() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("look around");
        app.dispatch_action(Action::Submit);
        let _turn = recv_resubmit_for_test(&mut rx);

        app.dispatch_action(Action::CancelRunningTool);
        assert!(rx.try_recv().is_err(), "nothing running, nothing asked");

        for id in ["call_slow", "call_slower"] {
            event(
                &mut app,
                sven_vocab::SessionEvent::ToolCallStarted(sven_vocab::ToolCall {
                    id: id.into(),
                    name: "run_model".into(),
                    args: serde_json::json!({}),
                }),
            )
            .await;
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        app.dispatch_action(Action::CancelRunningTool);
        match rx.try_recv() {
            Ok(AgentRequest::CancelTool { call_id }) => assert_eq!(call_id, "call_slower"),
            other => panic!("expected CancelTool, got {other:?}"),
        }
        assert!(app.is_agent_busy(), "the turn goes on");
    }

    /// Viewing a sub-agent's session, Ctrl+X stops that sub-agent's call
    /// started last, by the id it gave it; the parent's agent, which runs the
    /// sub-agent, is asked.
    #[tokio::test]
    async fn ctrl_x_in_a_sub_agents_session_stops_its_running_call() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("delegate it");
        app.dispatch_action(Action::Submit);
        let _turn = recv_resubmit_for_test(&mut rx);
        let parent = app.sessions.active_id.clone();
        event(
            &mut app,
            sven_vocab::SessionEvent::SubagentStarted {
                call_id: "call_task".into(),
                handle_id: "buf_0001".into(),
                description: "look around".into(),
                prompt: "look".into(),
                workdir: None,
            },
        )
        .await;
        for (id, done) in [("child_done", true), ("child_slow", false)] {
            let started = sven_vocab::SubagentUpdate::ToolCallStarted {
                id: id.into(),
                name: "shell".into(),
                args: serde_json::json!({"shell_command": "sleep 600"}),
            };
            event(
                &mut app,
                sven_vocab::SessionEvent::SubagentEvent {
                    call_id: "call_task".into(),
                    handle_id: "buf_0001".into(),
                    update: started,
                },
            )
            .await;
            if done {
                event(
                    &mut app,
                    sven_vocab::SessionEvent::SubagentEvent {
                        call_id: "call_task".into(),
                        handle_id: "buf_0001".into(),
                        update: sven_vocab::SubagentUpdate::ToolCallFinished {
                            id: id.into(),
                            name: "shell".into(),
                            output: "ok".into(),
                            is_error: false,
                        },
                    },
                )
                .await;
            }
        }
        let child = app.sessions.children[&parent][0].clone();
        app.switch_session(child);

        app.dispatch_action(Action::CancelRunningTool);
        match rx.try_recv() {
            Ok(AgentRequest::CancelTool { call_id }) => assert_eq!(call_id, "child_slow"),
            other => panic!("expected CancelTool, got {other:?}"),
        }
    }

    /// An error is told, not taken for the turn's end: a turn retries a
    /// failed request and goes on. A message typed after it waits for the
    /// turn's real end instead of reaching an agent that is still working.
    #[tokio::test]
    async fn a_message_typed_after_an_error_waits_for_the_turn_to_end() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("fix the parser");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);

        event(
            &mut app,
            sven_vocab::SessionEvent::Error("the server is busy; asking again".into()),
        )
        .await;
        assert!(app.is_agent_busy(), "the turn still runs");
        app.inject_input("then run the tests");
        app.dispatch_action(Action::Submit);
        assert_eq!(app.queued_len(), 1, "queued, not sent");
        assert!(rx.try_recv().is_err(), "nothing sent mid-turn");

        event(&mut app, sven_vocab::SessionEvent::TurnComplete).await;
        match rx.try_recv() {
            Ok(AgentRequest::Submit { content, .. }) => assert_eq!(content, "then run the tests"),
            other => panic!("expected the queued message, got {other:?}"),
        }
    }

    /// Sending a queued message now steers the running turn instead of
    /// stopping it: it joins the conversation where the turn takes it, and
    /// one the turn ends without is the next message.
    #[tokio::test]
    async fn send_now_steers_the_running_turn_and_is_never_lost() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("fix the parser");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);
        assert!(app.is_agent_busy());

        app.inject_input("use the new lexer");
        app.dispatch_action(Action::Submit);
        app.dispatch_action(Action::FocusQueue);
        app.dispatch_action(Action::ForceSubmitQueuedMessage);
        match rx.try_recv() {
            Ok(AgentRequest::Steer { content }) => assert_eq!(content, "use the new lexer"),
            other => panic!("expected Steer, got {other:?}"),
        }
        assert!(!app.is_abort_pending(), "the turn is not stopped");
        assert_eq!(app.queued_len(), 0);
        assert_eq!(
            user_texts(&app),
            ["fix the parser"],
            "shown once the turn takes it"
        );

        event(
            &mut app,
            sven_vocab::SessionEvent::Steered {
                text: "use the new lexer".into(),
            },
        )
        .await;
        assert_eq!(user_texts(&app), ["fix the parser", "use the new lexer"]);
        event(&mut app, sven_vocab::SessionEvent::TurnComplete).await;
        assert!(rx.try_recv().is_err(), "a taken message is not sent again");

        // One the turn ends without is sent next.
        app.inject_input("now the docs");
        app.dispatch_action(Action::Submit);
        let _second = rx.try_recv();
        app.inject_input("and the changelog");
        app.dispatch_action(Action::Submit);
        app.dispatch_action(Action::FocusQueue);
        app.dispatch_action(Action::ForceSubmitQueuedMessage);
        assert!(matches!(rx.try_recv(), Ok(AgentRequest::Steer { .. })));
        event(&mut app, sven_vocab::SessionEvent::TurnComplete).await;
        match rx.try_recv() {
            Ok(AgentRequest::Submit { content, .. }) => assert_eq!(content, "and the changelog"),
            other => panic!("expected the missed message as the next turn, got {other:?}"),
        }
    }

    /// Everything queued while the agent works is its next turn, together.
    #[tokio::test]
    async fn the_queue_is_sent_together_when_the_turn_ends() {
        let (mut app, mut rx) = App::for_testing();
        app.inject_input("fix the parser");
        app.dispatch_action(Action::Submit);
        let _first = recv_resubmit_for_test(&mut rx);
        for text in ["keep the tests", "then commit"] {
            app.inject_input(text);
            app.dispatch_action(Action::Submit);
        }
        assert_eq!(app.queued_len(), 2);
        event(&mut app, sven_vocab::SessionEvent::TurnComplete).await;
        match rx.try_recv() {
            Ok(AgentRequest::Submit { content, .. }) => {
                assert_eq!(content, "keep the tests\n\nthen commit")
            }
            other => panic!("expected one Submit, got {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "one turn, not two");
        assert_eq!(app.queued_len(), 0);
    }

    // ── /resume ───────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn resume_command_opens_the_session_picker() {
        let (mut app, _rx) = App::for_testing();
        assert!(app.view_named("library").is_none());

        app.inject_input("/resume");
        app.dispatch_action(Action::Submit);

        assert_eq!(
            app.focused_view_name(),
            "library",
            "it opens beside the chat with focus"
        );
    }

    #[tokio::test]
    async fn session_picker_navigation_and_close() {
        let (mut app, _rx) = App::for_testing();
        app.open_with(crate::views::library::LibraryView::listing(vec![
            unified_entry("session-a"),
            unified_entry("session-b"),
        ]));
        app.dispatch_action(Action::SessionPickerNext);
        assert!(
            app.view_named("library").is_some(),
            "moving keeps the library open"
        );
        app.dispatch_action(Action::SessionPickerClose);
        assert!(app.view_named("library").is_none());
    }

    /// What submitting `line` to a fresh terminal session does, in words:
    /// whether it quits, what reaches the agent, and what the person sees.
    async fn effects_of(line: &str) -> String {
        let (mut app, mut rx) = App::for_testing();
        app.chat
            .push_segment(crate::chat::segment::ChatSegment::Message(
                sven_model::Message::user("earlier"),
            ));
        let session = app.sessions.active_id.clone();
        let mut effects = Vec::new();
        if app.submit_user_input(line) {
            effects.push("quit".to_string());
        }
        while let Ok(request) = rx.try_recv() {
            effects.push(match request {
                AgentRequest::GenerateTitle { .. } => continue,
                AgentRequest::Resubmit {
                    new_user_content,
                    model_override,
                    mode_override,
                    ..
                } => format!(
                    "send {new_user_content:?} model {:?} mode {mode_override:?}",
                    model_override.map(|c| format!("{}/{}", c.provider, c.name))
                ),
                AgentRequest::Goal { command, .. } => format!("goal {command:?}"),
                other => {
                    let debug = format!("{other:?}");
                    let name = debug.split([' ', '(', '{']).next().unwrap_or_default();
                    format!("request {name}")
                }
            });
        }
        if let Some(notice) = &app.agent.notice {
            effects.push(format!("notice {notice:?}"));
        }
        match app.focused_view_name() {
            "viewer" => effects.push(format!("pager {:?}", app.shown_view_first_line())),
            "inspector" => effects.push("inspector".to_string()),
            "library" => effects.push("session picker".to_string()),
            _ => {}
        }
        for toast in &app.ui.toasts {
            effects.push(format!("toast {:?}", toast.message));
        }
        if let Some(model) = &app.session.staged_model {
            effects.push(format!("next model {}/{}", model.provider, model.name));
        }
        if let Some(mode) = app.session.staged_mode {
            effects.push(format!("next mode {mode}"));
        }
        if app.queue.abort_pending {
            effects.push("abort pending".to_string());
        }
        if app.sessions.active_id != session {
            effects.push("new session".to_string());
        }
        effects.push(format!("chat {:?}", user_texts(&app)));
        effects.join("; ")
    }

    /// Every built-in command, and lines that are not one, as the terminal
    /// carries them out. `/think-limit <n>` is left out: it sets a
    /// process-wide override other tests would observe.
    #[tokio::test]
    async fn what_the_terminal_does_with_each_kind_of_line() {
        let mut actual = Vec::new();
        for (line, _) in GOLDEN {
            actual.push(format!("{line} => {}", effects_of(line).await));
        }
        let expected: Vec<String> = GOLDEN
            .iter()
            .map(|(line, effects)| format!("{line} => {effects}"))
            .collect();
        assert_eq!(actual, expected);
    }

    /// A command in the Neovim buffer applies a model or mode at once and
    /// quits on `/quit`; nothing else it asks for is carried out there.
    #[tokio::test]
    async fn a_command_in_the_buffer_applies_at_once() {
        let mut applied = Vec::new();
        for line in [
            "/quit",
            "/model openai/gpt-4o",
            "/mode plan",
            "/clear",
            "/goal x",
        ] {
            let (mut app, mut rx) = App::for_testing();
            let quit = app.submit_nvim_command(line);
            applied.push(format!(
                "{line} => quit {quit} model {} mode {} sent {}",
                app.session.model_display,
                app.session.mode,
                rx.try_recv().is_ok()
            ));
        }
        let (app, _rx) = App::for_testing();
        let start = app.session.model_display.clone();
        assert_eq!(
            applied,
            [
                format!("/quit => quit true model {start} mode agent sent false"),
                "/model openai/gpt-4o => quit false model openai/gpt-4o mode agent sent false"
                    .to_string(),
                format!("/mode plan => quit false model {start} mode plan sent false"),
                format!("/clear => quit false model {start} mode agent sent false"),
                format!("/goal x => quit false model {start} mode agent sent false"),
            ]
        );
    }

    const GOLDEN: &[(&str, &str)] = &[
        (
            "hello",
            r#"send "hello" model None mode None; chat ["earlier", "hello"]"#,
        ),
        ("/doesnotexist foo", r#"chat ["earlier"]"#),
        ("/quit", r#"quit; chat ["earlier"]"#),
        ("/abort", r#"abort pending; chat ["earlier"]"#),
        ("/clear", "chat []"),
        ("/compact", r#"request Compact; chat ["earlier"]"#),
        ("/new", "new session; chat []"),
        (
            "/refresh",
            r#"toast "Commands, skills and agents refreshed"; chat ["earlier"]"#,
        ),
        ("/resume", r#"session picker; chat ["earlier"]"#),
        (
            "/goal ship it",
            r#"goal Set { objective: "ship it", max_turns: None, check: None }; chat ["earlier", "/goal ship it"]"#,
        ),
        (
            "/goal",
            r#"pager "No goal is set. Set one using /goal command"; chat ["earlier"]"#,
        ),
        (
            "/goal check",
            r#"pager "/goal check needs a command, or off."; chat ["earlier"]"#,
        ),
        (
            "/think-limit",
            r#"pager "Thinking-loop watchdog: no live override"; chat ["earlier"]"#,
        ),
        (
            "/think-limit off",
            r#"toast "Thinking-loop watchdog override cleared"; chat ["earlier"]"#,
        ),
        ("/mcp", r#"inspector; chat ["earlier"]"#),
        (
            "/mcp auth docs",
            r#"toast "MCP servers are not available: the session has not started yet"; chat ["earlier"]"#,
        ),
        (
            "/mcp add docs https://mcp.example.com/mcp",
            r#"toast "MCP servers are not available: the session has not started yet"; chat ["earlier"]"#,
        ),
        (
            "/share",
            r#"request Share; notice "sharing: the session's history goes to the server"; chat ["earlier"]"#,
        ),
        ("/skills", r#"inspector; chat ["earlier"]"#),
        ("/subagents", r#"inspector; chat ["earlier"]"#),
        ("/peers", r#"inspector; chat ["earlier"]"#),
        ("/context", r#"inspector; chat ["earlier"]"#),
        ("/tools", r#"inspector; chat ["earlier"]"#),
        ("/mode plan", r#"next mode plan; chat ["earlier"]"#),
        (
            "/mode",
            r#"pager "Use /mode with one of: agent, plan, research."; chat ["earlier"]"#,
        ),
        (
            "/mode bogus",
            r#"pager "unknown mode \"bogus\": the modes are research, plan, agent"; chat ["earlier"]"#,
        ),
        (
            "/model openai/gpt-4o",
            r#"next model openai/gpt-4o; chat ["earlier"]"#,
        ),
        ("/model", r#"chat ["earlier"]"#),
        (
            "/provider openai",
            r#"next model openai/openrouter/auto; chat ["earlier"]"#,
        ),
        (
            "/architect design it",
            r#"send "design it" model None mode None; chat ["earlier", "design it"]"#,
        ),
    ];

    fn unified_entry(id: &str) -> sven_session_store::UnifiedSessionEntry {
        sven_session_store::UnifiedSessionEntry {
            session_id: id.to_string(),
            path: std::path::PathBuf::from(format!("/sessions/{id}.json")),
            title: id.to_string(),
            status: sven_session_store::ChatStatus::Completed,
            parent_session_id: None,
            usage: None,
            updated_at: chrono::Utc::now(),
            is_legacy: false,
            working_directory: None,
            origin: None,
            labels: Vec::new(),
        }
    }
}
