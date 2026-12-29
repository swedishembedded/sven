// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The TUI's top-level async event loop: wires up the agent task, the
//! embedded Neovim process (if enabled), and the `tokio::select!` that
//! multiplexes agent events, terminal events, questions, toasts, and the
//! animation tick into calls on `App`'s other methods.

use std::sync::Arc;

use crossterm::event::EventStream;
use futures::StreamExt;
use ratatui::{layout::Rect, DefaultTerminal};
use sven_machines::AgentEvent;
use sven_mcp_client::{McpEvent, McpManager, ServerStatus};
use sven_model::Message;
use sven_tools_agent::QuestionRequest;
use sven_tui_nvim::NvimBridge;
use tokio::sync::{mpsc, oneshot};

use crate::ui::FocusPane;
use crate::{
    agent::{kernel_session_task, AgentRequest},
    app::{App, Notice},
    chat::segment::ChatSegment,
    keys::Action,
    overlay::question::{watch_withdrawal, QuestionModal},
};

impl App {
    /// Run the TUI event loop.
    pub async fn run(mut self, mut terminal: DefaultTerminal) -> anyhow::Result<()> {
        let (submit_tx, submit_rx) = mpsc::channel::<AgentRequest>(64);
        let (event_tx, event_rx) = mpsc::channel::<AgentEvent>(512);
        let (question_tx, mut question_rx) = mpsc::channel::<sven_tools_agent::QuestionRequest>(4);
        let (toast_tx, mut toast_rx) = mpsc::channel::<crate::ui::toast::Toast>(32);
        let (notice_tx, mut notice_rx) = mpsc::channel::<Notice>(8);
        let (withdrawn_tx, mut withdrawn_rx) = mpsc::channel::<String>(8);
        let mut from_elsewhere = self.from_elsewhere.take();
        let (voice_tx, mut voice_rx) = mpsc::channel::<crate::voice::VoiceEvent>(64);
        self.voice.tx = Some(voice_tx);
        self.question_withdrawn_tx = Some(withdrawn_tx);
        self.toast_tx = Some(toast_tx);
        self.notice_tx = Some(notice_tx);

        // Store the sender so that agents spawned for new/switched-to sessions
        // all route their questions through the same handler in the run loop.
        self.question_tx = Some(question_tx.clone());

        self.agent.tx = Some(submit_tx.clone());
        // Register the initial session's agent channels in its entry so that
        // switch_session() finds them and does NOT spawn a second agent when the
        // user switches away and then returns to this session.
        let initial_id = self.sessions.active_id.clone();
        if let Some(entry) = self.sessions.get_mut(&initial_id) {
            entry.agent_tx = Some(submit_tx.clone());
            entry.agent_cancel = self.agent.cancel.clone();
        }
        // Remove per-agent event_rx - events now flow through the mux channel.
        // Set up a forwarding task: per-session events → (SessionId, AgentEvent) mux.
        let active_id = self.sessions.active_id.clone();
        let mux_tx = self.sessions.multi_event_tx.clone();
        // What a session this process runs has in flight is noted beside its
        // trajectory as its events pass; one running elsewhere keeps its own.
        // A conversation running elsewhere (`sven attach`, or one of the server) keeps its own record.
        let server = self.server_agent_for(&active_id);
        let mut inflight = (self.agent_task.is_none() && server.is_none()).then(|| {
            sven_frontend::inflight::InFlightTap::beside(
                &self
                    .session_path
                    .clone()
                    .unwrap_or_else(|| sven_session_store::session_path(active_id.as_str())),
            )
        });
        tokio::spawn(async move {
            let mut rx = event_rx;
            while let Some(event) = rx.recv().await {
                if let Some(inflight) = inflight.as_mut() {
                    inflight.observe(&event);
                }
                if mux_tx.send((active_id.clone(), event)).await.is_err() {
                    break;
                }
            }
        });

        let mut session_ready: Option<oneshot::Receiver<SessionReady>> = None;
        if let Some(task) = self.agent_task.take().or(server) {
            // A conversation running elsewhere: its agent is not started here.
            tokio::spawn(task(submit_rx, event_tx, question_tx.clone()));
        } else {
            let cfg = self.config.clone();
            let mode = self.session.mode;
            let approval = self.approval;
            let startup_model_cfg = self.session.model_cfg.clone();
            let cancel_handle_task = self.agent.cancel.clone();
            let shared_skills_task = self.shared_skills.clone();
            let shared_agents_task = self.shared_agents.clone();
            let mut launch = self.launch.clone();
            launch.conversation = Some(self.sessions.active_id.as_str().to_string());
            let (mcp_tx, mcp_rx) = oneshot::channel::<SessionReady>();
            tokio::spawn(async move {
                kernel_session_task(
                    cfg,
                    startup_model_cfg,
                    mode,
                    approval,
                    submit_rx,
                    event_tx,
                    question_tx,
                    cancel_handle_task,
                    shared_skills_task,
                    shared_agents_task,
                    Some(mcp_tx),
                    launch,
                )
                .await;
            });
            // The manager arrives in the loop below, when the session is
            // ready: the first frame and the keys never wait for it (RSP-11).
            self.startup.session_pending = true;
            session_ready = Some(mcp_rx);
        }

        if !self.chat.segments().is_empty() {
            let messages: Vec<Message> = self
                .chat
                .segments()
                .iter()
                .filter_map(|seg| {
                    if let ChatSegment::Message(m) = seg {
                        Some(m.clone())
                    } else {
                        None
                    }
                })
                .collect();
            if !messages.is_empty() {
                let _ = submit_tx.send(AgentRequest::LoadHistory(messages)).await;
            }
            if let Some(restore) = self.restore_goal_request() {
                let _ = submit_tx.send(restore).await;
            }
            self.rerender_chat();
            if let Ok(size) = terminal.size() {
                let layout = self.layout_for(Rect::new(0, 0, size.width, size.height));
                self.layout.chat_height = layout.chat_inner_height().max(1);
            }
            self.scroll_to_bottom();
        }

        if !self.nvim.disabled {
            let (nvim_width, nvim_height) = if let Ok(size) = terminal.size() {
                let layout = self.layout_for(Rect::new(0, 0, size.width, size.height));
                (
                    layout.chat_pane.width.saturating_sub(2),
                    layout.chat_inner_height().max(1),
                )
            } else {
                (80, 24)
            };

            match NvimBridge::spawn(nvim_width, nvim_height).await {
                Ok(mut bridge) => {
                    if let Err(e) = bridge.configure_buffer().await {
                        tracing::warn!("Failed to configure Neovim buffer: {}", e);
                    }
                    self.nvim.flush_notify = Some(bridge.flush_notify.clone());
                    self.nvim.submit_notify = Some(bridge.submit_notify.clone());
                    self.nvim.quit_notify = Some(bridge.quit_notify.clone());
                    self.nvim.screen = Some(bridge.screen());
                    let bridge = Arc::new(tokio::sync::Mutex::new(bridge));
                    self.nvim.ops = Some(crate::app::nvim_worker::spawn_worker(
                        bridge.clone(),
                        self.background.answers_tx(),
                    ));
                    self.nvim.bridge = Some(bridge);
                }
                Err(e) => {
                    tracing::error!("Failed to spawn Neovim: {}. Chat view will be degraded.", e);
                }
            }

            if self.nvim.bridge.is_some() && !self.chat.segments().is_empty() {
                self.rerender_chat();
                self.scroll_to_bottom();
            }
        }

        if let Some(qm) = self.queue.messages.pop_front() {
            self.chat
                .push_segment(ChatSegment::Message(Message::user(&qm.content)));
            self.rerender_chat();
            self.send_to_agent(qm);
        }

        let mut crossterm_events = EventStream::new();
        let mut answers = self
            .background
            .rx
            .take()
            .expect("run takes the answers of the background once");
        if let Some(start) = self.windows_start.take() {
            self.start_windows(start).await;
            self.start_window_writer();
        }
        if let Some(name) = self.open_on_start.take() {
            self.open_view(name);
        }

        // Animation tick: fires every 80 ms while the agent is busy, giving
        // smooth 12-fps animations without spinning when the agent is idle.
        let mut anim_tick = tokio::time::interval(tokio::time::Duration::from_millis(80));
        anim_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // Enable bracketed paste. Mouse capture and the Kitty
        // keyboard-enhancement flags are set up exactly once, in
        // `run_tui` (`src/main.rs`), gated on
        // `supports_keyboard_enhancement()`. Pushing the keyboard flags a
        // second time here used to create an unbalanced Push/Pop pair
        // against `run_tui`'s single Pop on exit, which could leave a
        // terminal that doesn't fully support the protocol relying on the
        // raw escape-timeout heuristic to disambiguate `ESC` from the start
        // of an arrow-key sequence - and could leave the terminal stuck in
        // enhanced-keyboard mode after an unclean exit.
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableBracketedPaste);

        // Whether the next turn of the loop draws (RSP-8): at once after a
        // key; after other messages only when no animation tick runs, else
        // at the tick, so a fast stream costs one frame per tick.
        let mut redraw = true;
        loop {
            // ── Layout cache update ───────────────────────────────────────────
            if let Ok(size) = terminal.size() {
                let layout = self.layout_for(Rect::new(0, 0, size.width, size.height));
                self.cache_layout(&layout);
            }

            // ── Cursor scroll adjustment ──────────────────────────────────────
            if self.edit.message_index.is_some() {
                self.adjust_edit_scroll();
            } else {
                self.adjust_input_scroll();
            }

            // ── The person's editor, over the whole terminal ──────────────────
            if let Some((path, line)) = self.pending_editor.take() {
                if let Err(e) = crate::app::changes::run_editor(&path, line) {
                    self.ui
                        .push_toast(crate::ui::toast::Toast::info(format!("no editor: {e}")));
                }
                self.needs_terminal_recover = true;
            }

            // ── Terminal recovery after tool calls ────────────────────────────
            if self.needs_terminal_recover {
                self.needs_terminal_recover = false;
                use crossterm::{
                    event::{
                        EnableMouseCapture, KeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
                    },
                    execute,
                };
                let raw_was_disabled = !crossterm::terminal::is_raw_mode_enabled().unwrap_or(true);
                if raw_was_disabled {
                    let _ = crossterm::terminal::enable_raw_mode();
                    let _ = terminal.clear();
                }
                let _ = execute!(std::io::stdout(), EnableMouseCapture);
                let _ = execute!(
                    std::io::stdout(),
                    PushKeyboardEnhancementFlags(
                        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                            | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
                            | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
                            | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
                    )
                );
            }

            // ── Neovim's newest screen, read without waiting (RSP-4) ──────────
            let nvim_screen = self.nvim.screen.as_ref().map(|s| s.borrow().clone());
            let no_lines = Vec::new();
            let (nvim_lines, nvim_draw_scroll, nvim_cursor) = match &nvim_screen {
                Some(screen) => (screen.lines.as_ref(), 0usize, Some(screen.cursor)),
                None => (&no_lines, self.chat.scroll_offset, None),
            };

            // ── Draw ──────────────────────────────────────────────────────────
            if redraw {
                terminal.draw(|frame| {
                    self.view(frame, nvim_lines, nvim_draw_scroll, nvim_cursor);
                })?;
            }

            // ── Event select ──────────────────────────────────────────────────
            let flush_notify_clone = self.nvim.flush_notify.clone();
            let submit_notify_clone = self.nvim.submit_notify.clone();
            let quit_notify_clone = self.nvim.quit_notify.clone();
            let outbox_ready = self.agent.outbox.ready();
            let nvim_ready = self.nvim.outbox.ready();
            let woke = tokio::select! {
                // A key first, before any waiting message (RSP-6).
                biased;
                Some(Ok(term_event)) = crossterm_events.next() => {
                    if self.handle_term_event(term_event) { break; }
                    Woke::Terminal
                }
                Some((session_id, agent_event)) = self.recv_agent_event() => {
                    if self.take_agent_batch(session_id, agent_event) { break; }
                    Woke::Message
                }
                // The session is built: its tool servers and their events.
                ready = once_from(&mut session_ready) => {
                    self.session_built(ready.ok(), &submit_tx);
                    Woke::Message
                }
                Some(answer) = answers.recv() => {
                    self.receive_background(answer);
                    Woke::Message
                }
                // Room in the agent's channel for requests that waited for it.
                () = nvim_ready => {
                    self.nvim.outbox.flush();
                    Woke::Message
                }
                () = outbox_ready => {
                    self.agent.outbox.flush();
                    Woke::Message
                }
                Some(req) = question_rx.recv() => {
                    self.handle_question_request(req);
                    Woke::Message
                }
                Some(done) = next_from_elsewhere(&mut from_elsewhere) => {
                    self.take_from_elsewhere(done);
                    Woke::Message
                }
                Some(id) = withdrawn_rx.recv() => {
                    self.withdraw_question(&id);
                    Woke::Message
                }
                Some(toast) = toast_rx.recv() => {
                    self.ui.push_toast(toast);
                    Woke::Message
                }
                Some(notice) = notice_rx.recv() => {
                    self.show_link_notice(&notice);
                    Woke::Message
                }
                Some(event) = voice_rx.recv() => {
                    self.handle_voice_event(event);
                    Woke::Message
                }
                // A model list refreshed in the background (`/model` asks for
                // one each time it opens): an open menu shows the new models.
                () = sven_model_drivers::listing::listings_changed().notified(),
                    if self.ui.completion.is_some() => {
                    self.update_completion_overlay();
                    Woke::Message
                }
                // Idle-must-be-stable invariant: this is the ONLY branch that can
                // fire on a timer, and it is gated on a busy flag. When nothing is
                // busy the `select!` blocks on real events, so `terminal.draw()`
                // runs only when state actually changes and (thanks to ratatui's
                // cell diff) emits nothing for a stable view - no cursor flicker,
                // and the user can select/copy terminal text. It follows that
                // every path which sets a busy flag MUST have a path that clears
                // it (the turn-exit guard);
                // a stuck busy flag would repaint the screen at 12fps forever.
                _ = anim_tick.tick(), if self.ticking() => {
                    // Advance the clock-driven animation frame. This branch also
                    // serves as the display refresh for streaming text: TextDelta
                    // handlers only buffer incoming tokens; the actual render
                    // (build_display_from_segments + Neovim sync) is rate-limited
                    // here to 80ms so fast LLM streams don't starve keyboard events.
                    self.agent.anim_frame = self.agent.anim_frame.wrapping_add(1);
                    // A selection held beyond its area's edge scrolls it (SLC-2).
                    self.selection_tick();
                    // Listening alone animates the level meter; it must not
                    // re-render the chat or pull it to the bottom.
                    if self.agent.busy || self.sessions.any_background_busy() {
                        self.rerender_chat();
                        self.scroll_to_bottom();
                        self.nvim_scroll_to_bottom();
                    }
                    Woke::Tick
                }
                // Neovim finished drawing: its screen is new.
                _ = Self::nvim_notify_future(flush_notify_clone.as_deref()) => Woke::Terminal,
                _ = Self::nvim_notify_future(submit_notify_clone.as_deref()) => {
                    let _ = self.dispatch(Action::SubmitBufferToAgent);
                    Woke::Terminal
                }
                _ = Self::nvim_notify_future(quit_notify_clone.as_deref()) => {
                    break;
                }
            };
            redraw = draws_after(woke, self.ticking());
        }

        self.save_windows_on_exit().await;

        // Synchronous final save so messages are never lost on clean exit.
        // tokio::spawn tasks queued by save_history_async may not execute if the
        // runtime drops immediately after run() returns, so we flush here.
        self.save_history_sync();

        Ok(())
    }

    /// Shows a question from the agent, watching for its withdrawal.
    pub(crate) fn handle_question_request(&mut self, req: QuestionRequest) {
        tracing::debug!(id = %req.id, count = req.questions.len(), "question request received");
        let answer_tx = match &self.question_withdrawn_tx {
            Some(withdrawn) => watch_withdrawal(req.id.clone(), req.answer_tx, withdrawn.clone()),
            None => req.answer_tx,
        };
        self.ui.question_modal = Some(QuestionModal::new(
            req.id,
            req.questions,
            req.link,
            answer_tx,
        ));
        self.ui.focus = FocusPane::Input;
    }

    /// Takes down the question `id` if it is the one on screen: whoever
    /// asked it no longer wants the answer.
    pub(crate) fn withdraw_question(&mut self, id: &str) {
        if self
            .ui
            .question_modal
            .as_ref()
            .is_some_and(|m| m.id() == id)
        {
            self.ui.question_modal = None;
        }
    }

    pub(crate) async fn recv_agent_event(
        &mut self,
    ) -> Option<(sven_session_store::SessionId, AgentEvent)> {
        self.sessions.multi_event_rx.recv().await
    }

    /// Takes `first` and every agent event already waiting, up to
    /// [`BATCH`], before the next frame (RSP-7): many events, one frame.
    /// Whether to quit.
    pub(crate) fn take_agent_batch(
        &mut self,
        session_id: sven_session_store::SessionId,
        first: AgentEvent,
    ) -> bool {
        if self.handle_agent_event(session_id, first) {
            return true;
        }
        for _ in 1..BATCH {
            let Ok((session_id, event)) = self.sessions.multi_event_rx.try_recv() else {
                break;
            };
            if self.handle_agent_event(session_id, event) {
                return true;
            }
        }
        false
    }

    /// Whether the animation tick runs: an answer streams, a session works
    /// in the background, or voice listens.
    fn ticking(&self) -> bool {
        self.agent.busy
            || self.sessions.any_background_busy()
            || self.voice.is_listening()
            || self.ui.selection_edge.is_some()
    }

    async fn nvim_notify_future(notify: Option<&tokio::sync::Notify>) {
        match notify {
            Some(n) => n.notified().await,
            None => std::future::pending().await,
        }
    }
}

/// The most agent events one turn of the loop takes before it draws
/// (SL-SPEC-012 RSP-7).
const BATCH: usize = 256;

/// What woke the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Woke {
    /// A key, a click, a paste, a resize, or Neovim's new screen.
    Terminal,
    /// A message: the agent, a worker's answer, a question, a toast.
    Message,
    /// The animation clock.
    Tick,
}

/// Whether the loop draws after what woke it (RSP-8): a key's echo at once;
/// a message at once only when no tick runs, else at the next tick.
fn draws_after(woke: Woke, ticking: bool) -> bool {
    match woke {
        Woke::Terminal | Woke::Tick => true,
        Woke::Message => !ticking,
    }
}

// ── MCP event consumer ────────────────────────────────────────────────────────

/// Background task that consumes `McpEvent`s and shows each one's notice as
/// a toast. When `ToolsChanged` fires, the agent re-reads its MCP tools, so a
/// server's refreshed list (or a server that just connected or signed in)
/// reaches the live session, held to its `tools.only` / `tools.disabled`.
async fn mcp_event_consumer(
    manager: Arc<McpManager>,
    answers_tx: mpsc::UnboundedSender<crate::app::view_host::Answer>,
    mut rx: mpsc::Receiver<McpEvent>,
    toast_tx: mpsc::Sender<crate::ui::toast::Toast>,
    notice_tx: mpsc::Sender<Notice>,
    agent_tx: mpsc::Sender<AgentRequest>,
) {
    use sven_mcp_client::NoticeLevel;
    while let Some(event) = rx.recv().await {
        if matches!(event, McpEvent::ToolsChanged) {
            let _ = agent_tx.send(AgentRequest::RefreshMcpTools).await;
            // The slash menu follows the servers' prompts (RSP-12).
            let _ = answers_tx.send(crate::app::view_host::Answer::McpPrompts(
                manager.prompts().await,
            ));
        }
        // A sign-in link is shown whole, to copy, whatever the browser did.
        if let McpEvent::SignInLink { server, url } = &event {
            let _ = notice_tx
                .send(Notice {
                    text: sven_mcp_client::sign_in_link(server, url),
                    copy: Some(url.clone()),
                })
                .await;
            continue;
        }
        let Some((level, text)) = event.notice() else {
            continue;
        };
        let toast = match level {
            NoticeLevel::Info => crate::ui::toast::Toast::info(text),
            NoticeLevel::Success => crate::ui::toast::Toast::success(text),
            NoticeLevel::Warning => crate::ui::toast::Toast::warning(text),
            NoticeLevel::Error => {
                crate::ui::toast::Toast::error(format!("{text} · /mcp for details"))
            }
        };
        let _ = toast_tx.send(toast).await;
    }
}

/// What the session task hands over when the session is built.
pub(crate) type SessionReady = (Arc<McpManager>, mpsc::Receiver<McpEvent>);

/// What a oneshot slot delivers, once: its value, or an error when the
/// sender went without sending. An empty slot never completes, so it is
/// safe in a `select!` that runs again after the slot was taken.
async fn once_from<T>(
    slot: &mut Option<oneshot::Receiver<T>>,
) -> Result<T, oneshot::error::RecvError> {
    let Some(receiver) = slot.as_mut() else {
        return std::future::pending().await;
    };
    let delivered = receiver.await;
    *slot = None;
    delivered
}

impl App {
    /// The session task built the session (`ready`), or ended without one
    /// (`None`; it said why as an event). Starts what needs its manager: the
    /// toasts of its events, the prompt commands, and the naming of a server
    /// that has not answered when the bound passes (RSP-11, RSP-12).
    pub(crate) fn session_built(
        &mut self,
        ready: Option<SessionReady>,
        agent_tx: &mpsc::Sender<AgentRequest>,
    ) {
        self.startup.session_pending = false;
        let Some((manager, events)) = ready else {
            return;
        };
        self.mcp_manager = Some(Arc::clone(&manager));
        let answers_tx = self.background.answers_tx();
        let discover = Arc::clone(&manager);
        let first = answers_tx.clone();
        tokio::spawn(async move {
            let _ = first.send(crate::app::view_host::Answer::McpPrompts(
                discover.prompts().await,
            ));
        });
        if let Some(toast_tx) = self.toast_tx.clone() {
            let waiting = Arc::clone(&manager);
            tokio::spawn(async move {
                name_slow_servers(&waiting, &toast_tx).await;
            });
        }
        if let (Some(toast_tx), Some(notice_tx)) = (&self.toast_tx, &self.notice_tx) {
            let (toast_tx, notice_tx) = (toast_tx.clone(), notice_tx.clone());
            let agent_tx = agent_tx.clone();
            tokio::spawn(async move {
                mcp_event_consumer(manager, answers_tx, events, toast_tx, notice_tx, agent_tx)
                    .await;
            });
        }
    }

    /// The MCP prompts the servers offer now: the slash menu's commands.
    pub(crate) fn set_mcp_prompts(&mut self, prompts: Vec<sven_mcp_client::McpPromptInfo>) {
        let Some(manager) = self.mcp_manager.clone() else {
            return;
        };
        self.prompt_commands.set(
            prompts
                .into_iter()
                .map(|info| {
                    let command = crate::commands::mcp::McpPromptCommand::from_info(
                        info.clone(),
                        Arc::clone(&manager),
                    );
                    (info, command)
                })
                .collect(),
        );
        self.rebuild_commands();
    }
}

/// Waits until every tool server answered, at most the bound headless runs
/// wait, then names those that did not in a toast: their tools join when
/// they answer (RSP-12).
async fn name_slow_servers(
    manager: &Arc<McpManager>,
    toasts: &mpsc::Sender<crate::ui::toast::Toast>,
) {
    let bound = std::time::Duration::from_millis(sven_frontend::MCP_TOOLS_WAIT_MS);
    if manager.wait_until_answered(bound).await {
        return;
    }
    let slow: Vec<String> = manager
        .server_statuses()
        .await
        .into_iter()
        .filter(|s| {
            matches!(
                s.status,
                ServerStatus::Initializing | ServerStatus::Connecting
            )
        })
        .map(|s| s.name)
        .collect();
    if !slow.is_empty() {
        let _ = toasts
            .send(crate::ui::toast::Toast::warning(format!(
                "MCP server {} did not answer in {} s; its tools join when it does",
                slow.iter()
                    .map(|n| format!("'{n}'"))
                    .collect::<Vec<_>>()
                    .join(", "),
                bound.as_secs()
            )))
            .await;
    }
}

/// The next action of another surface, or never without recording.
async fn next_from_elsewhere(
    from: &mut Option<tokio::sync::mpsc::UnboundedReceiver<crate::app::elsewhere::FromElsewhere>>,
) -> Option<crate::app::elsewhere::FromElsewhere> {
    match from {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;

    /// SL-SPEC-012 RSP-8: a key is echoed at once; a message is drawn at
    /// once only when no animation tick runs, else at the tick.
    #[test]
    fn a_key_draws_at_once_and_a_message_waits_for_the_tick_that_runs() {
        assert!(draws_after(Woke::Terminal, true));
        assert!(draws_after(Woke::Terminal, false));
        assert!(draws_after(Woke::Tick, true));
        assert!(
            draws_after(Woke::Message, false),
            "nothing ticks: draw it now"
        );
        assert!(!draws_after(Woke::Message, true), "the tick draws it");
    }

    /// SL-SPEC-012 RSP-7, VER-W14: the events already waiting are taken in
    /// one turn, up to the bound, before a frame; none is lost, and the
    /// streamed text holds every delta in order.
    #[tokio::test]
    async fn the_events_that_wait_are_taken_before_one_frame_and_none_is_lost() {
        let (mut app, _rx) = App::for_testing();
        let sid = app.sessions.active_id.clone();
        let tx = app.sessions.multi_event_tx.clone();
        for i in 0..300 {
            tx.send((sid.clone(), AgentEvent::TextDelta(format!("{i},"))))
                .await
                .expect("the channel holds 512");
        }
        let (session_id, first) = app.recv_agent_event().await.expect("an event");
        assert!(!app.take_agent_batch(session_id, first));
        let expected: String = (0..BATCH).map(|i| format!("{i},")).collect();
        assert_eq!(app.chat.streaming_buffer, expected, "one batch, in order");
        let (session_id, first) = app.recv_agent_event().await.expect("the rest waits");
        assert!(!app.take_agent_batch(session_id, first));
        let all: String = (0..300).map(|i| format!("{i},")).collect();
        assert_eq!(app.chat.streaming_buffer, all, "no delta is lost");
        assert!(
            app.sessions.multi_event_rx.try_recv().is_err(),
            "nothing left"
        );
    }
}
