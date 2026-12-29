// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for following one conversation
// from every surface, for its clients. If your team needs expertise in
// terminal interfaces for agent runtimes then you can procure our services
// by sending an email to info@swedishembedded.com.
//! The account's conversations on the server sven is signed in to, as the
//! terminal's library lists and opens them (SL-SPEC-004 TUI-26). An opened
//! one is a session whose agent is the server's conversation: the terminal
//! gets its entries and events from the server and sends its commands there,
//! as `sven rc attach --tui` does, and keeps no file of it here. The
//! application is handed the port when sven is signed in; a test hands it a
//! stand-in.

use std::sync::Arc;

use futures::future::BoxFuture;

use crate::app::{AgentTask, App};
pub use crate::views::library::SERVER_ORIGIN;

/// A conversation of the account, as the server lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceConversation {
    pub id: String,
    pub title: String,
    pub updated_at: chrono::DateTime<chrono::Utc>,
    /// The conversation is in the account's archive: out of "Chats", in "All
    /// chats" and "Archived" (SL-SPEC-014 ARC-3).
    pub archived: bool,
}

/// A place a new conversation can run in, as the server lists it
/// (SL-SPEC-004 TUI-27): one of the account's environments, or a directory on
/// one of its computers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicePlace {
    pub id: String,
    pub name: String,
    /// What it is and whether it is connected, for the list the person reads.
    pub detail: String,
}

/// The server's conversations: listed, started, and attached to.
pub trait ServiceConversations: Send + Sync {
    /// The places a conversation can be started in, connected ones first.
    /// An error is a sentence for the person.
    fn places(&self) -> BoxFuture<'static, Result<Vec<ServicePlace>, String>>;
    /// Starts an empty conversation in place `place` ([`ServicePlace::id`]),
    /// which every surface shows. An error is a sentence for the person.
    fn start_in(&self, place: &str) -> BoxFuture<'static, Result<ServiceConversation, String>>;
    /// The account's conversations, latest activity first. An error is a
    /// sentence for the person.
    fn list(&self) -> BoxFuture<'static, Result<Vec<ServiceConversation>, String>>;
    /// Archives conversation `id`, or takes it out of the archive. A server
    /// that keeps no archive says so.
    fn archive(&self, id: &str, archived: bool) -> BoxFuture<'static, Result<(), String>>;
    /// The agent that is conversation `id` at the server; none for an id the
    /// server cannot name.
    fn attach(&self, id: &str) -> Option<AgentTask>;
}

/// The port as the application holds it.
pub type SharedServiceConversations = Arc<dyn ServiceConversations>;

/// A conversation of the server as a library entry: no file, the server's
/// origin.
pub(crate) fn library_entry(c: ServiceConversation) -> sven_session_store::UnifiedSessionEntry {
    sven_session_store::UnifiedSessionEntry {
        session_id: c.id,
        path: std::path::PathBuf::new(),
        title: c.title,
        status: if c.archived {
            sven_session_store::ChatStatus::Archived
        } else {
            sven_session_store::ChatStatus::Active
        },
        parent_session_id: None,
        usage: None,
        updated_at: c.updated_at,
        is_legacy: false,
        working_directory: None,
        origin: Some(SERVER_ORIGIN.to_string()),
        labels: Vec::new(),
    }
}

impl App {
    /// Whether session `id` is a conversation of the server: its agent is
    /// the server's, and the terminal keeps no file of it.
    pub(crate) fn is_server_session(&self, id: &sven_session_store::SessionId) -> bool {
        self.sessions
            .get(id)
            .is_some_and(|e| e.origin.as_deref() == Some(SERVER_ORIGIN) && e.session_path.is_none())
    }

    /// The agent of session `id` when it is a conversation of the server.
    pub(crate) fn server_agent_for(&self, id: &sven_session_store::SessionId) -> Option<AgentTask> {
        if !self.is_server_session(id) {
            return None;
        }
        self.service_conversations.as_ref()?.attach(id.as_str())
    }
}
