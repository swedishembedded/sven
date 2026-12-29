// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Multi-session lifecycle: creating a new chat, switching the active chat,
//! snapshotting the active chat into its `SessionEntry` before it stops being
//! active, and (re)spawning the per-session agent task.

use std::sync::Arc;

use sven_machines::AgentEvent;
use sven_vocab::AgentMode;
use tokio::sync::mpsc;

use crate::ui::FocusPane;
use crate::{
    agent::AgentRequest,
    app::{
        agent_conn::AgentConn, chat_state::ChatState, input_state::EditState,
        queue_state::QueueState, App,
    },
};

impl App {
    /// Create a new chat session, make it active, and clear the current chat state.
    pub(crate) fn new_session(&mut self) {
        // Snapshot active chat into its session entry before creating the new one.
        self.save_active_to_session_entry();
        self.background.conversation = None;

        // Create the session entry and make it active.
        let new_id = self.sessions.create_session("New chat");
        self.sessions.active_id = new_id.clone();

        // Reset live chat/agent/input/queue/edit state for the new empty session.
        self.chat = ChatState::new();
        self.agent = AgentConn::new();
        self.session = crate::state::SessionState::new(self.config.model.clone(), AgentMode::Agent);
        self.input = crate::app::input_state::InputState::new();
        // Clear any in-flight queue and edit state from the previous session so
        // queued messages don't bleed into the new session's agent.
        self.queue = QueueState::new();
        self.edit = EditState::new();

        // Spawn an agent task; sets self.agent.tx and the entry's agent_tx/cancel.
        self.spawn_agent_for_session(&new_id);

        self.chat_title = "New chat".to_string();
        // Deferred: resolved lazily on first save (see `save_history_async`),
        // matching every other transient session.
        self.session_path = None;

        self.sessions.promote_to_top(&new_id);
        self.sessions.sync_list_selection_to_active();
        self.source_chat_shows_active();
        self.rerender_chat();
        self.ui.focus = FocusPane::Input;
    }

    /// Switch to a different session.
    ///
    /// A no-op (with a warning) if `target_id` is not already known to the
    /// session manager. This used to fall through and rebuild a *blank*
    /// chat under that id, which the next autosave would then write over the
    /// real on-disk session (see the regression test
    /// `switch_session_to_unregistered_id_does_not_truncate_disk`) - callers
    /// that want to switch to a session found on disk but not yet loaded
    /// (e.g. `/resume` picking a session older than the ones already loaded
    /// into the sidebar) must first register it with the session manager.
    pub(crate) fn switch_session(&mut self, target_id: sven_session_store::SessionId) {
        if !self.sessions.entries.contains_key(&target_id) {
            tracing::warn!(
                "switch_session: ignoring unknown session id {}",
                target_id.as_str()
            );
            return;
        }

        // Save active state; a read still going for the chat shown now is
        // superseded (its answer would be dropped).
        self.save_active_to_session_entry();
        self.background.conversation = None;

        // Swap in the target session's stored state.
        let target_chat = self
            .sessions
            .get_mut(&target_id)
            .and_then(|e| e.stored_chat.take());

        // With no chat in memory the conversation is read from the store on
        // a worker (RSP-3): the chat is a placeholder until it answers.
        // One with nothing to read starts blank.
        let load = if target_chat.is_none() {
            self.conversation_request(&target_id)
        } else {
            None
        };
        let target_chat = target_chat.unwrap_or_default();

        let old_chat = std::mem::replace(&mut self.chat, target_chat);
        let _ = old_chat; // already saved to session entry

        // Restore per-session model/mode state.
        let target_session_state = self
            .sessions
            .get_mut(&target_id)
            .and_then(|e| e.session_state.take())
            .unwrap_or_else(|| {
                crate::state::SessionState::new(self.config.model.clone(), AgentMode::Agent)
            });
        self.session = target_session_state;

        // Update active session ID.
        self.sessions.active_id = target_id.clone();

        // Swap agent tx (we keep background tasks running; just update which tx we use).
        let target_tx = self
            .sessions
            .get(&target_id)
            .and_then(|e| e.agent_tx.clone());
        let target_cancel = self
            .sessions
            .get(&target_id)
            .map(|e| e.agent_cancel.clone())
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(None)));
        let target_busy = self
            .sessions
            .get(&target_id)
            .map(|e| e.busy)
            .unwrap_or(false);

        // If the target session has no agent yet, spawn one.
        if target_tx.is_none() {
            self.spawn_agent_for_active_session();
            // New agent is idle; clear busy state so the chat list doesn't show a
            // spinner on the session we just switched to (avoids ghost spinner when
            // clicking list items while another session's change was in progress).
            // Still restore token metrics from the target session.
            self.agent.busy = false;
            self.agent.current_tool = None;
            if let Some(entry) = self.sessions.get(&target_id) {
                self.agent.total_context_tokens = entry.total_context_tokens;
                self.agent.total_context_pct = entry.total_context_pct;
                self.agent.total_output_tokens = entry.total_output_tokens;
                self.agent.total_cost_usd = entry.total_cost_usd;
                self.agent.cache_hit_pct = entry.cache_hit_pct;
                self.agent.context_pct = entry.context_pct;
                self.agent.current_tool = entry.current_tool.clone();
            }
            // Seed it with the history once it is read (restricted to this
            // branch so a live background session's thread is never
            // clobbered by a stale on-disk snapshot).
            if load.is_some() {
                self.background.unseeded.insert(target_id.clone());
            } else {
                self.seed_new_agent(None);
            }
        } else {
            self.agent.tx = target_tx;
            self.agent.cancel = target_cancel;
            self.agent.busy = target_busy;
            // Restore token-related fields from the target session.
            if let Some(entry) = self.sessions.get(&target_id) {
                self.agent.total_context_tokens = entry.total_context_tokens;
                self.agent.total_context_pct = entry.total_context_pct;
                self.agent.total_output_tokens = entry.total_output_tokens;
                self.agent.total_cost_usd = entry.total_cost_usd;
                self.agent.cache_hit_pct = entry.cache_hit_pct;
            }
        }

        // Update chat title and session path.
        self.chat_title = self
            .sessions
            .get(&target_id)
            .map(|e| e.title.clone())
            .unwrap_or_else(|| "Chat".to_string());
        self.session_path = self
            .sessions
            .get(&target_id)
            .and_then(|e| e.session_path.clone());

        // Cancel any in-progress inline edit so stale edit state doesn't bleed
        // into the newly active session.
        self.edit.clear();

        // Restore the target session's input buffer and queue (or reset to empty).
        let (target_input_buffer, target_input_cursor, target_input_attachments, target_queue) =
            if let Some(entry) = self.sessions.get_mut(&target_id) {
                (
                    entry.stored_input_buffer.take().unwrap_or_default(),
                    entry.stored_input_cursor.take().unwrap_or(0),
                    entry.stored_input_attachments.take().unwrap_or_default(),
                    entry.stored_queue.take().unwrap_or_else(QueueState::new),
                )
            } else {
                (String::new(), 0, Vec::new(), QueueState::new())
            };
        self.input.buffer = target_input_buffer;
        self.input.cursor = target_input_cursor;
        self.input.scroll_offset = 0;
        self.input.attachments = target_input_attachments;
        self.queue = target_queue;

        self.sessions.sync_list_selection_to_active();
        self.source_chat_shows_active();
        self.rerender_chat();
        self.scroll_to_bottom();
        if let Some(request) = load {
            self.start_conversation_read(request);
        }
    }

    /// Gives the agent just spawned for the active session its history (when
    /// read) and its goal, paused if it was running.
    pub(crate) fn seed_new_agent(&mut self, messages: Option<Vec<sven_model::Message>>) {
        if let Some(messages) = messages.filter(|m| !m.is_empty()) {
            if let Some(tx) = self.agent.tx.clone() {
                let _ = self
                    .agent
                    .outbox
                    .send(&tx, AgentRequest::LoadHistory(messages));
            }
        }
        if let (Some(tx), Some(restore)) = (self.agent.tx.clone(), self.restore_goal_request()) {
            let _ = self.agent.outbox.send(&tx, restore);
        }
    }

    /// Load `target_id`'s trajectory from disk (native ATIF session file, or
    /// a legacy YAML chat via the read-only importer), refresh the session
    /// entry's metadata from it, and return both the display chat and the
    /// same steps as LLM messages.
    ///
    /// Blocks: used only by the restore of the windows before the event loop
    /// starts. A switch of conversation reads on a worker instead
    /// ([`Self::start_conversation_read`]).
    ///
    /// Returns `None` when the entry is unknown or has no backing file.
    pub(crate) fn load_chat_and_history_from_disk(
        &mut self,
        target_id: &sven_session_store::SessionId,
    ) -> Option<(ChatState, Vec<sven_model::Message>)> {
        let mut request = self.conversation_request(target_id)?;
        // Only the files: the sub-agent buffer is the switch's fallback.
        request.buffer = None;
        let read = crate::app::conversation_load::read_from_store(request)?;
        Some(self.adopt_read(target_id, read))
    }

    /// Snapshot the current active session's chat state into its SessionEntry.
    ///
    /// For idle sessions that have a `session_path` (i.e. their content is
    /// already persisted on disk), the snapshot is stored but then immediately
    /// evicted (`stored_chat` cleared) to free memory.  Busy background
    /// sessions keep their `stored_chat` so incoming agent event segments are
    /// not lost.
    fn save_active_to_session_entry(&mut self) {
        let active_id = self.sessions.active_id.clone();
        // A conversation a chat pane keeps stays in memory: it is drawn
        // from here (SL-SPEC-012 ARC-6).
        let shown = self.kept_by_a_pane(&active_id);
        let loading = self.loading_conversation();
        if let Some(entry) = self.sessions.get_mut(&active_id) {
            // A placeholder is not the conversation: it is read again.
            entry.stored_chat = (!loading).then(|| self.chat.clone());
            entry.stored_input_buffer = Some(self.input.buffer.clone());
            entry.stored_input_cursor = Some(self.input.cursor);
            entry.stored_input_attachments = Some(self.input.attachments.clone());
            entry.stored_queue = Some(self.queue.clone());
            entry.session_state = Some(self.session.clone());
            entry.session_path = self.session_path.clone();
            entry.busy = self.agent.busy;
            entry.current_tool = self.agent.current_tool.clone();
            entry.title = self.chat_title.clone();
            entry.context_pct = self.agent.context_pct;
            entry.total_context_tokens = self.agent.total_context_tokens;
            entry.total_context_pct = self.agent.total_context_pct;
            entry.total_output_tokens = self.agent.total_output_tokens;
            entry.total_cost_usd = self.agent.total_cost_usd;
            entry.cache_hit_pct = self.agent.cache_hit_pct;
            entry.updated_at = chrono::Utc::now();

            // Evict stored_chat for idle sessions that have a backing file.
            // Busy sessions must keep their chat state in memory so that
            // background agent events can still push segments into it.
            let has_disk_backing = entry
                .session_path
                .as_ref()
                .map(|p| p.exists())
                .unwrap_or(false);
            if !entry.busy && has_disk_backing && !shown {
                entry.stored_chat = None;
            }
        }
    }

    /// Spawn a new local agent task for the currently active session.
    fn spawn_agent_for_active_session(&mut self) {
        let id = self.sessions.active_id.clone();
        self.spawn_agent_for_session(&id);
    }

    /// Spawn a new local agent task for the given session ID, updating
    /// `self.agent` (if it's the active session) and the entry's `agent_tx`.
    fn spawn_agent_for_session(&mut self, id: &sven_session_store::SessionId) {
        let (submit_tx, submit_rx) = mpsc::channel::<AgentRequest>(64);
        let (evt_tx, evt_rx) = mpsc::channel::<AgentEvent>(512);
        // Reuse the shared question sender so all sessions route questions
        // through the single question_rx in run().  Fall back to a disconnected
        // channel only in tests where run() was never called.
        let question_tx = self.question_tx.clone().unwrap_or_else(|| {
            let (tx, _) = mpsc::channel::<sven_tools_agent::QuestionRequest>(4);
            tx
        });
        let cancel = Arc::new(tokio::sync::Mutex::new(None));

        if *id == self.sessions.active_id {
            self.agent.tx = Some(submit_tx.clone());
            self.agent.cancel = cancel.clone();
        }
        if let Some(entry) = self.sessions.get_mut(id) {
            entry.agent_tx = Some(submit_tx);
            entry.agent_cancel = cancel.clone();
        }

        // Forwarding task. What the session has in flight is noted beside
        // its trajectory as its events pass.
        let mux_tx = self.sessions.multi_event_tx.clone();
        let session_id = id.clone();
        // A conversation of the server keeps its own record: no file here.
        let mut inflight = (!self.is_server_session(id)).then(|| {
            sven_frontend::inflight::InFlightTap::beside(
                &self
                    .sessions
                    .get(id)
                    .and_then(|e| e.session_path.clone())
                    .unwrap_or_else(|| sven_session_store::session_path(id.as_str())),
            )
        });
        tokio::spawn(async move {
            let mut rx = evt_rx;
            while let Some(event) = rx.recv().await {
                if let Some(inflight) = inflight.as_mut() {
                    inflight.observe(&event);
                }
                if mux_tx.send((session_id.clone(), event)).await.is_err() {
                    break;
                }
            }
        });

        // A conversation of the server: its agent is the server's (TUI-26).
        if let Some(task) = self.server_agent_for(id) {
            tokio::spawn(task(submit_rx, evt_tx, question_tx));
            return;
        }
        let cfg = self.config.clone();
        let mode = self.session.mode;
        let startup_model_cfg = self.session.model_cfg.clone();
        let shared_skills = self.shared_skills.clone();
        let shared_agents = self.shared_agents.clone();
        // Each session's task records its own conversation's journal.
        let mut launch = self.launch.clone();
        launch.conversation = Some(id.as_str().to_string());

        tokio::spawn(crate::agent::kernel_session_task(
            cfg,
            startup_model_cfg,
            mode,
            self.approval,
            submit_rx,
            evt_tx,
            question_tx,
            cancel,
            shared_skills,
            shared_agents,
            None, // mcp_manager_tx - not needed for sub-session restarts
            launch,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{session_manager::SessionEntry, App};
    use sven_session_store::SessionId;

    /// Write a two-message ATIF trajectory to `path` under `session_id`,
    /// mirroring how `SessionEntry::to_trajectory` + `write_trajectory_atomic`
    /// persist a session in production.
    fn write_test_trajectory(path: &std::path::Path, session_id: &str, user_text: &str) {
        let mut entry = SessionEntry::new_blank("Test session");
        entry.id = SessionId::from_string(session_id.to_string());
        let mut chat = ChatState::new();
        chat.set_segments(vec![
            crate::chat::segment::ChatSegment::Message(sven_model::Message::user(user_text)),
            crate::chat::segment::ChatSegment::Message(sven_model::Message::assistant("ok")),
        ]);
        let trajectory = entry.to_trajectory(&chat, None, None);
        atif::persist::write_trajectory_atomic(path, &trajectory, None)
            .expect("write test trajectory");
    }

    #[tokio::test]
    async fn switch_session_to_unregistered_id_does_not_truncate_disk() {
        // Regression test for a bug where switching to a session id that was
        // never registered with the SessionManager fell through to a blank
        // ChatState under that id - which the next autosave would then write
        // back over the real file the id happens to name.
        let (mut app, _rx) = App::for_testing();
        let original_active = app.sessions.active_id.clone();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("victim.json");
        write_test_trajectory(&path, "victim-session", "do not touch me");
        let before = std::fs::read_to_string(&path).unwrap();

        // Deliberately not registered via `ensure_registered` or `register` -
        // simulates an id arriving from somewhere outside the currently-known
        // session set.
        let unknown_id = SessionId::from_string("victim-session".to_string());
        app.switch_session(unknown_id.clone());

        assert_eq!(
            app.sessions.active_id, original_active,
            "switch_session must not adopt an unknown id as active"
        );
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            before, after,
            "switch_session must not touch a file for an id it never registered"
        );
    }

    #[tokio::test]
    async fn a_session_cut_off_mid_call_reopens_interrupted_and_its_call_answered() {
        let (mut app, _rx) = App::for_testing();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut.json");
        let id = SessionId::from_string("cut-session".to_string());
        let mut entry = SessionEntry::new_blank("Cut session");
        entry.id = id.clone();
        let mut chat = ChatState::new();
        chat.set_segments(vec![
            crate::chat::segment::ChatSegment::Message(sven_model::Message::user("deploy")),
            crate::chat::segment::ChatSegment::Message(sven_model::Message::tool_call(
                "c1", "shell", "{}",
            )),
        ]);
        atif::persist::write_trajectory_atomic(
            &path,
            &entry.to_trajectory(&chat, None, None),
            None,
        )
        .unwrap();
        // The process stopped while the call ran.
        let record = sven_session_store::inflight::InFlightRecord::beside(&path);
        record.note_turn();
        record.note_call_started("c1", "shell");
        entry.session_path = Some(path);
        app.sessions.register(entry);

        let (chat, messages) = app.load_chat_and_history_from_disk(&id).unwrap();

        assert_eq!(
            messages.last().and_then(|m| match &m.content {
                sven_model::MessageContent::ToolResult { content, .. } => content.as_text(),
                _ => None,
            }),
            Some(sven_session_store::inflight::INTERRUPTED_CALL),
            "the model continues knowing the call may have taken effect"
        );
        assert!(
            chat.segments().iter().any(|s| matches!(
                s,
                crate::chat::segment::ChatSegment::Error(text)
                    if text.starts_with("interrupted") && text.contains("shell")
            )),
            "the person is told"
        );
        assert!(!record.path().exists(), "taken once");
    }

    #[tokio::test]
    async fn load_chat_and_history_from_disk_returns_both_display_chat_and_messages() {
        let (mut app, _rx) = App::for_testing();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resumed.json");
        write_test_trajectory(&path, "resumed-session", "what is 2+2?");

        let id = SessionId::from_string("resumed-session".to_string());
        let mut entry = SessionEntry::new_blank("Resumed session");
        entry.id = id.clone();
        entry.session_path = Some(path);
        app.sessions.register(entry);

        let (chat, messages) = app
            .load_chat_and_history_from_disk(&id)
            .expect("trajectory on disk must load");

        assert_eq!(
            chat.segments().len(),
            2,
            "both messages must be in the display chat"
        );
        assert_eq!(
            messages.len(),
            2,
            "both messages must be seedable LLM history"
        );
        assert_eq!(messages[0].role, sven_model::Role::User);
        assert_eq!(messages[0].as_text(), Some("what is 2+2?"));
        assert_eq!(messages[1].role, sven_model::Role::Assistant);
    }

    #[tokio::test]
    async fn load_chat_and_history_from_disk_is_none_for_unknown_id() {
        let (mut app, _rx) = App::for_testing();
        let id = SessionId::from_string("nonexistent".to_string());
        assert!(app.load_chat_and_history_from_disk(&id).is_none());
    }
}
