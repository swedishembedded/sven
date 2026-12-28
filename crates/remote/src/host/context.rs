// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What every session of a `sven rc` host shares.

use std::path::PathBuf;
use std::sync::Arc;

use sven_bootstrap::Config;
use sven_control::ControlEvent;
use tokio::sync::mpsc;

use super::conversation_files::ShareReach;
use super::upload::Upload;
use super::{environment, preview, questions, terminal};
use crate::client::RemoteClient;
use crate::sessions::SessionStore;

/// What every session shares.
pub(super) struct SessionContext {
    /// The number and digest of the catalog last sent to the server
    /// (SL-SPEC-011 RES-9): the number grows only when the catalog changes.
    pub(super) catalog: super::slash::CatalogState,
    pub(super) config: Arc<Config>,
    pub(super) working_dir: PathBuf,
    /// Run by a site for its own web conversations (`sven rc --hosted`).
    pub(super) hosted: bool,
    /// See [`HostOptions::shared_workdir`].
    pub(super) shared_workdir: bool,
    /// See [`HostOptions::share_reach`].
    pub(super) share_reach: ShareReach,
    pub(super) openai_base_url: String,
    pub(super) token: String,
    /// The server, for the files a session's tools publish to its
    /// conversation.
    pub(super) client: RemoteClient,
    pub(super) uploads: mpsc::Sender<Upload>,
    /// Where each session's own conversation is kept between turns.
    pub(super) sessions: SessionStore,
    /// Where a session's tool calls that need permission are asked about.
    pub(super) asks: mpsc::Sender<ControlEvent>,
    /// How long a session opening waits for its MCP servers' tools.
    pub(super) mcp_tools_wait_ms: u64,
    /// What the host's environment lends its sessions (an editor's tools).
    pub(super) environment: Arc<environment::Environment>,
    pub(super) questions: Arc<questions::Questions>,
    /// The shells the server opened here.
    pub(super) terminals: Arc<terminal::Terminals>,
    /// The loopback web requests relayed for the server.
    pub(super) previews: Arc<preview::Previews>,
    /// The sub-agent slots of every session here, held to the limit the
    /// server sets (`set_limits`, [`sven_control::limits`]).
    pub(super) subagent_slots: Arc<sven_tool_api::subagent_slots::SubagentSlots>,
    /// The document processing budget of every session here: conversions
    /// at once and a document worker's memory, as the server sets it
    /// (`set_limits`, [`sven_control::limits`]).
    pub(super) document_budget: Arc<sven_tool_api::document_budget::DocumentBudget>,
    /// The memory stores of every session here, each home's opened once.
    pub(super) memory_stores: sven_bootstrap::memory_stores::MemoryStores,
    /// The signed-in server's skills, read once for every session here
    /// within the configured window (`skills.served_reuse_secs`).
    pub(super) served_skills: Option<sven_mcp_client::served_cache::ServedSkills>,
    /// The conversations' journals, kept with the server.
    pub(super) journals: super::journals::SharedJournals,
    /// The revision each conversation's loop holds, shared with the fronts.
    pub(super) loop_revisions: Arc<super::loops::LoopRevisions>,
}
