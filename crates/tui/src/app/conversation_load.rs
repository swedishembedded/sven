// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that stay responsive
// while they read large stores, for its clients. If your team needs
// expertise in responsive terminal user interfaces then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Reading a conversation off the drawing task (SL-SPEC-012 RSP-3). A switch
//! of conversation shows the target at once with a "loading" chat; a worker
//! reads the session store and answers with the chat and the history, tagged
//! by the conversation and the generation of the request. An answer that is
//! not the newest request's is dropped, so a fast switch A, B, C shows C.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use atif::Trajectory;
use sven_bootstrap::OutputBufferStore;
use sven_session_store::SessionId;

use crate::app::{
    chat_state::ChatState, construct::conversation_record_to_chat_segment,
    session_manager::SessionEntry, App,
};
use crate::chat::segment::ChatSegment;

/// What a worker needs to read one conversation: copied from its entry, so
/// the worker touches no application state.
pub(crate) struct ConversationRequest {
    pub id: SessionId,
    /// The native session file.
    pub session_path: Option<PathBuf>,
    /// A legacy chat document, read only when there is no session file.
    pub legacy_path: Option<PathBuf>,
    /// A sub-agent's output buffer: its handle and the store that holds it.
    pub buffer: Option<(String, Arc<tokio::sync::Mutex<OutputBufferStore>>)>,
}

/// A conversation as the store holds it, ready to be taken into the app.
pub(crate) struct ConversationRead {
    pub segments: Vec<ChatSegment>,
    pub call_results: HashMap<String, atif::CallResult>,
    /// The same steps as the model's messages, to seed a fresh agent.
    pub messages: Vec<sven_model::Message>,
    /// The whole trajectory, for the entry's metadata and its sub-agent
    /// children; none for a sub-agent's raw output buffer.
    pub trajectory: Option<Trajectory>,
}

impl std::fmt::Debug for ConversationRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversationRead")
            .field("segments", &self.segments.len())
            .finish_non_exhaustive()
    }
}

/// Carries out a read, on a worker: the store, or a test's stand-in.
pub(crate) type ConversationReader =
    Arc<dyn Fn(ConversationRequest) -> Option<ConversationRead> + Send + Sync>;

/// The store as the terminal reads it: the session file, else the legacy
/// chat, else a sub-agent's output buffer. Blocks; runs on a worker.
pub(crate) fn read_from_store(request: ConversationRequest) -> Option<ConversationRead> {
    read_files(&request).or_else(|| read_buffer(&request))
}

/// A native session file, or a legacy chat read by the importer. A run of
/// it cut off mid-turn has its cut-off calls answered as interrupted and
/// the person is told.
fn read_files(request: &ConversationRequest) -> Option<ConversationRead> {
    let mut interrupted = None;
    let trajectory = if let Some(path) = request.session_path.clone() {
        sven_session_store::load_session_from(&path)
            .ok()
            .map(|mut trajectory| {
                interrupted =
                    sven_frontend::inflight::reopen_interrupted(&path, &mut trajectory.steps);
                trajectory
            })
    } else if let Some(legacy_path) = request.legacy_path.clone() {
        let doc = sven_session_store::load_chat_from(&legacy_path).ok()?;
        Some(sven_session_store::import_legacy_chat_document(&doc))
    } else {
        None
    }?;

    let mut segments: Vec<ChatSegment> =
        sven_session_store::steps_to_conversation_records(&trajectory.steps)
            .into_iter()
            .filter_map(conversation_record_to_chat_segment)
            .collect();
    segments.extend(interrupted.map(ChatSegment::Error));
    Some(ConversationRead {
        segments,
        call_results: crate::app::session_trajectory::saved_call_results(&trajectory),
        messages: sven_session_store::steps_to_messages(&trajectory.steps),
        trajectory: Some(trajectory),
    })
}

/// The raw buffer of a sub-agent session that pre-dates the ACP rewrite.
/// Rarely needed; nothing when it is empty.
fn read_buffer(request: &ConversationRequest) -> Option<ConversationRead> {
    use sven_model::{Message, MessageContent, Role};
    let (handle, store) = request.buffer.as_ref()?;
    let content = store.blocking_lock().read_all(handle).unwrap_or_default();
    if content.is_empty() {
        return None;
    }
    Some(ConversationRead {
        segments: vec![ChatSegment::Message(Message {
            role: Role::Assistant,
            content: MessageContent::Text(content),
            reasoning: None,
            sampled: None,
        })],
        call_results: HashMap::new(),
        messages: Vec::new(),
        trajectory: None,
    })
}

impl App {
    /// The request that reads `id`, when its entry has anything to read.
    pub(crate) fn conversation_request(&self, id: &SessionId) -> Option<ConversationRequest> {
        let entry = self.sessions.get(id)?;
        let buffer = entry
            .buffer_handle
            .clone()
            .map(|handle| (handle, Arc::clone(&self.buffer_store)));
        (entry.session_path.is_some() || entry.legacy_path.is_some() || buffer.is_some()).then(
            || ConversationRequest {
                id: id.clone(),
                session_path: entry.session_path.clone(),
                legacy_path: entry.legacy_path.clone(),
                buffer,
            },
        )
    }

    /// Whether the chat shows a conversation that a worker still reads.
    pub(crate) fn loading_conversation(&self) -> bool {
        self.background.conversation.is_some()
    }

    /// Starts reading `request`'s conversation as the newest request: the
    /// chat is a placeholder until the answer comes.
    pub(crate) fn start_conversation_read(&mut self, request: ConversationRequest) {
        let id = request.id.clone();
        let generation = self.background.next_generation();
        self.background.conversation = Some((id.clone(), generation));
        let reader = self.background.reader.clone();
        self.background
            .spawn(move || crate::app::view_host::Answer::Conversation {
                id,
                generation,
                read: reader(request).map(Box::new),
            });
    }

    /// Takes a worker's answer: shown only when it is the newest request's
    /// (RSP-3). Messages typed meanwhile were queued; they go now.
    pub(crate) fn conversation_read(
        &mut self,
        id: SessionId,
        generation: u64,
        read: Option<ConversationRead>,
    ) {
        if self.background.conversation.as_ref() != Some(&(id.clone(), generation)) {
            return;
        }
        self.background.conversation = None;
        let (chat, messages) = match read {
            Some(read) => self.adopt_read(&id, read),
            None => (ChatState::new(), Vec::new()),
        };
        self.chat = chat;
        // The read refreshed the entry's title and persisted usage.
        if let Some(entry) = self.sessions.get(&id) {
            self.chat_title = entry.title.clone();
            self.agent.total_context_tokens = entry.total_context_tokens;
            self.agent.total_output_tokens = entry.total_output_tokens;
            self.agent.total_cost_usd = entry.total_cost_usd;
        }
        if self.background.unseeded.remove(&id) {
            self.seed_new_agent(Some(messages));
        }
        self.rerender_chat();
        self.scroll_to_bottom();
        if !self.agent.busy {
            self.after_turn(true);
        }
    }

    /// Takes a read into the entry of `id` (metadata, sub-agent children)
    /// and returns the display chat with the history as model messages.
    pub(crate) fn adopt_read(
        &mut self,
        id: &SessionId,
        read: ConversationRead,
    ) -> (ChatState, Vec<sven_model::Message>) {
        if let Some(trajectory) = &read.trajectory {
            self.refresh_entry_from(id, trajectory);
        }
        let mut chat = ChatState::new();
        chat.set_segments(read.segments);
        chat.call_results = read.call_results;
        (chat, read.messages)
    }

    /// Refreshes the entry's metadata from the full trajectory, since
    /// listing reads only header approximations, and restores its sub-agent
    /// children (lazily: listing deliberately excludes them).
    fn refresh_entry_from(&mut self, id: &SessionId, trajectory: &Trajectory) {
        if let Some(entry) = self.sessions.get_mut(id) {
            let is_legacy = entry.is_legacy;
            let legacy_path = entry.legacy_path.clone();
            let refreshed =
                SessionEntry::from_trajectory_into(trajectory, id.clone(), None, is_legacy);
            entry.title = refreshed.title;
            entry.status = refreshed.status;
            entry.created_at = refreshed.created_at;
            entry.updated_at = refreshed.updated_at;
            entry.legacy_path = legacy_path;
            // The chat view omits copied-context steps: carry them on the
            // entry so the next save doesn't delete them from the file.
            entry.copied_context_steps = refreshed.copied_context_steps;
            entry.workspace_revision = refreshed.workspace_revision;
            // Restore persisted usage only when the entry has no live data yet
            // (i.e. this session has never been active in this process run).
            if entry.total_output_tokens == 0 && entry.total_cost_usd == 0.0 {
                entry.total_context_tokens = refreshed.total_context_tokens;
                entry.total_output_tokens = refreshed.total_output_tokens;
                entry.total_cost_usd = refreshed.total_cost_usd;
            }
        }
        if let Some(children) = &trajectory.subagent_trajectories {
            crate::app::session_subagents::restore_subagent_children(
                &mut self.sessions,
                id,
                children,
            );
        }
    }
}
