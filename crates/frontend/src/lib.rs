// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Shared agent-wiring layer for Sven frontends.
//!
//! This crate provides the common abstractions and background tasks used by
//! the `sven-tui` (ratatui terminal UI), `sven-ci` (headless) and `sven-acp`
//! (editor) surfaces. It contains:
//!
//! - [`SessionController`] - the one controller of a session's lifecycle: it
//!   assembles a kernel session from the configuration, wires its questions
//!   and approvals to whoever answers them ([`Gates`]), and rebuilds it with
//!   the conversation carried over when the mode or the model changes. Every
//!   surface opens its sessions through it.
//! - [`Settings`] / [`TuiConfig`] - the whole configuration file, the
//!   interactive UI's own `tui:` section included
//! - `AgentRequest` / `kernel_session_task` - the background task that drives
//!   a controller session for the TUI and forwards its `AgentEvent` stream
//! - [`slash`] - the one reading of what a typed slash command asks for,
//!   shared by the terminal and the remote host
//! - `control_socket` - the control protocol of one session on a local Unix
//!   socket, its server and its client (`--control-socket`, `sven attach`)
//! - `ChatSegment` - the display-layer chat data model
//! - `ModelDirective`, `QueuedMessage` - shared config types
//!
//! ## Architecture
//!
//! ```text
//! sven (CLI)      sven-ci (headless)      sven-acp        sven-tui
//!      │                  │                   │               │
//!      └──────────────────┴────── sven-frontend ─────────────┘
//!                       (SessionController)
//!                                │
//! ┌─────────────┬────────────────┼──────────────┬──────────────┐
//! sven-bootstrap  sven-machines  sven-tool-registry  sven-control  sven-commands
//! ```
//!
//! The slash-command vocabulary (`SlashCommand`, `CommandRegistry`, and the
//! builtin `/…` commands) lives in the lower-tier `sven-commands` crate, not
//! here - this crate re-exports it at its historical `commands` module path
//! (`pub use sven_commands as commands`) so `sven-tui` is unaffected.

pub mod agent;
pub mod context_usage;
pub mod control_socket;
pub mod controller;
mod diagnostics;
#[cfg(test)]
mod diagnostics_tests;
pub mod goal;
pub mod inflight;
pub mod isolation;
pub mod journal;
pub mod loop_hosting;
pub mod markdown;
pub mod printable;
pub mod projection;
pub mod queue;
#[cfg(test)]
mod recall_tests;
mod reporting;
mod resubmit;
pub mod segment;
mod session_options;
pub mod settings;
pub mod slash;
pub mod tool_view;
pub mod types;

/// Compatibility re-export of the `SlashCommand` vocabulary, which lives in
/// `sven-commands` (a lower-tier crate - the commands only need `sven-vocab`,
/// `sven-workspace`, `sven-mcp-client`, `sven-model`, and `sven-machines`,
/// never anything `sven-frontend`-specific), and this crate depends on it.
/// Every existing `sven_frontend::commands::*` path keeps compiling.
pub use sven_commands as commands;

// ── Convenience re-exports ────────────────────────────────────────────────────

pub use agent::{kernel_session_task, AgentRequest, SessionLaunch};
pub use context_usage::{ContextCategory, ContextInputs, ContextUsage, McpToolsUsage};
pub use controller::{
    machine_for, AbortSlot, Gates, RequestError, SessionController, SessionOptions, SessionSpec,
    SubmitError,
};
pub use projection::{
    projection_channel, projection_to_session_state, MachineProjection, ProjectionRx, ProjectionTx,
};
pub use segment::{
    messages_for_resubmit, segment_at_line, segment_editable_text, segment_is_removable,
    segment_is_rerunnable, segment_short_preview, segment_tool_call_id,
    tool_result_insert_position, tool_runs, ChatSegment, ToolRun,
};
pub use settings::{
    ChatConfig, ClipboardConfig, KeysConfig, Layout, LoopsConfig, LoopsOpen, Settings, TuiConfig,
    VoiceConfig, WindowOpen, WindowsConfig,
};
pub use sven_control::loops::LoopAction;
pub use sven_session_model::{SubagentActivity, SubagentState};
pub use sven_turn::Decoding;
pub use types::{FrontendOptions, ModelDirective, QueuedMessage, SessionMeta};

/// How long a session whose first message can come at once waits for its MCP
/// servers to list their tools, so the first answer can already use them. It
/// waits no longer than the slowest answer; a server slower than this still
/// reaches the session once it lists them.
pub const MCP_TOOLS_WAIT_MS: u64 = 20_000;
