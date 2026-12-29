// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Test-only `App` constructors and state-injection helpers, shared by the
//! `#[cfg(test)]` suites in `submit.rs` and elsewhere in the crate.

use crate::{
    agent::AgentRequest,
    app::{App, AppOptions},
    keys::Action,
    ui::FocusPane,
};

#[cfg(test)]
impl App {
    /// An app for a test. The test process keeps every per-user directory
    /// (config, model cache, data) under a root of its own, so a test never
    /// reads the person's cached model lists or writes into their data.
    pub fn for_testing() -> (Self, tokio::sync::mpsc::Receiver<AgentRequest>) {
        static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        let root = ROOT.get_or_init(|| tempfile::tempdir().expect("a temporary state root"));
        sven_roots::set_state_root(root.path()).expect("the tests' own state root");
        let opts = AppOptions {
            mode: sven_vocab::AgentMode::Agent,
            initial_prompt: None,
            no_nvim: true,
            model_override: None,
            trace_path: None,
            load_trace_path: None,
            open_resume_picker: false,
            approval: sven_vocab::ApprovalMode::Auto,
            agent_task: None,
            launch: Default::default(),
            presence_activity: None,
            attach_service: None,
            service_conversations: None,
            open_server_conversation: None,
            from_elsewhere: None,
            no_color: false,
            in_tmux: false,
            windows: None,
            record: None,
        };
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let mut app =
            Self::new(sven_frontend::Settings::default(), opts).expect("the default key map");
        app.agent.tx = Some(tx.clone());
        // As `run` does: the session keeps its agent's sender, so switching
        // away and back reaches the same agent.
        let active = app.sessions.active_id.clone();
        if let Some(entry) = app.sessions.get_mut(&active) {
            entry.agent_tx = Some(tx);
        }
        (app, rx)
    }

    pub fn inject_input(&mut self, text: &str) {
        self.input.buffer = text.to_string();
        self.input.cursor = text.len();
    }

    pub fn input_buffer_for_test(&self) -> &str {
        &self.input.buffer
    }

    pub async fn dispatch_action(&mut self, action: Action) -> bool {
        self.dispatch(action).await
    }

    /// The first line of the view in focus, as its probe reads it.
    pub fn shown_view_first_line(&self) -> String {
        self.tab
            .pane(self.focused_pane())
            .and_then(|p| p.view.probe().into_iter().next())
            .unwrap_or_default()
    }

    /// The screen drawn at `w` x `h`, cell by cell.
    pub fn screen_buffer(&mut self, w: u16, h: u16) -> ratatui::buffer::Buffer {
        use ratatui::{backend::TestBackend, layout::Rect, Terminal};
        let layout = self.layout_for(Rect::new(0, 0, w, h));
        self.cache_layout(&layout);
        self.build_display_from_segments();
        let mut terminal = Terminal::new(TestBackend::new(w, h)).expect("a test terminal");
        terminal
            .draw(|f| self.view(f, &Vec::new(), 0, None))
            .expect("a frame");
        terminal.backend().buffer().clone()
    }

    /// The screen drawn at `w` x `h`, as text, one line per row.
    pub fn screen_text(&mut self, w: u16, h: u16) -> String {
        let buf = self.screen_buffer(w, h);
        (0..buf.area.height)
            .map(|y| {
                let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
                format!("{}\n", row.trim_end())
            })
            .collect()
    }

    /// Waits until every piece of work the app sent off the drawing task
    /// has answered, and takes each answer as the drawing task does. It
    /// waits for the outcomes, never for a time (no flaky tests).
    /// Handles every agent event its sessions sent so far, as the event
    /// loop of `run` does.
    pub async fn drain_agent_events_for_test(&mut self) {
        while let Ok((id, event)) = self.sessions.multi_event_rx.try_recv() {
            self.handle_agent_event(id, event).await;
        }
    }

    pub async fn settle_background(&mut self) {
        while self.background.outstanding > 0 {
            let rx = self
                .background
                .rx
                .as_mut()
                .expect("no event loop took the answers");
            let answer = rx
                .recv()
                .await
                .expect("the background sender lives in the app");
            self.receive_background(answer).await;
        }
    }

    pub fn is_agent_busy(&self) -> bool {
        self.agent.busy
    }

    pub fn queued_len(&self) -> usize {
        self.queue.messages.len()
    }

    pub fn model_display(&self) -> &str {
        &self.session.model_display
    }

    pub fn simulate_turn_complete(&mut self) {
        self.agent.busy = false;
    }

    pub fn inject_chat_user_message(&mut self, text: &str) -> usize {
        let idx = self.chat.segments().len();
        self.chat
            .push_segment(crate::chat::segment::ChatSegment::Message(
                sven_model::Message::user(text),
            ));
        idx
    }

    pub fn start_editing_segment(&mut self, seg_idx: usize, new_text: &str) {
        self.edit.message_index = Some(seg_idx);
        self.edit.buffer = new_text.to_string();
        self.edit.cursor = new_text.len();
        self.edit.original_text = Some(new_text.to_string());
        self.ui.focus = FocusPane::Input;
    }

    pub fn is_abort_pending(&self) -> bool {
        self.queue.abort_pending
    }

    pub async fn simulate_aborted(&mut self, partial_text: &str) {
        use crate::chat::segment::ChatSegment;
        use sven_model::Message;

        self.chat.streaming_buffer.clear();
        self.chat.streaming_is_thinking = false;
        if !partial_text.is_empty() {
            self.chat
                .push_segment(ChatSegment::Message(Message::assistant(partial_text)));
        }
        self.agent.busy = false;
        self.agent.current_tool = None;
    }
}
