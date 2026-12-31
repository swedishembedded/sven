// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Top-level TUI application state and event loop.

pub(crate) mod activity;
pub(crate) mod agent_conn;
pub(crate) mod agent_events;
#[cfg(test)]
mod agents_tests;
pub(crate) mod attach_picker;
pub mod attach_service;
#[cfg(test)]
mod attach_service_tests;
#[cfg(test)]
mod attach_tests;
#[cfg(test)]
mod border_tests;
pub(crate) mod borders;
#[cfg(test)]
mod cards_tests;
pub(crate) mod catalog;
pub(crate) mod changes;
pub(crate) mod chat_draw;
pub(crate) mod chat_menu;
pub(crate) mod chat_ops;
pub(crate) mod chat_scroll;
#[cfg(test)]
mod chat_selection_tests;
pub(crate) mod chat_state;
pub(crate) mod chat_streaming;
pub(crate) mod chat_text;
pub(crate) mod chat_timeline;
#[cfg(test)]
mod chat_view_tests;
pub(crate) mod chats;
#[cfg(test)]
mod chats_tests;
pub(crate) mod construct;
pub(crate) mod conversation_load;
#[cfg(test)]
mod conversation_load_tests;
#[cfg(test)]
mod demo_shots;
pub(crate) mod dispatch;
pub(crate) mod dispatch_chat;
pub(crate) mod dispatch_input;
pub mod elsewhere;
#[cfg(test)]
mod elsewhere_tests;
pub(crate) mod file_dialog;
#[cfg(test)]
mod file_dialog_tests;
pub(crate) mod follow;
#[cfg(test)]
mod follow_tests;
pub(crate) mod goal;
pub(crate) mod hit_test;
pub(crate) mod input_state;
pub(crate) mod layout_cache;
pub(crate) mod layouts;
#[cfg(test)]
mod layouts_tests;
pub(crate) mod library;
pub(crate) mod menu;
#[cfg(test)]
mod menu_tests;
pub(crate) mod nvim_state;
pub(crate) mod nvim_worker;
pub(crate) mod outbox;
pub(crate) mod oversight;
pub(crate) mod palette;
pub(crate) mod prompt;
pub(crate) mod queue_state;
pub(crate) mod record_view;
pub(crate) mod render;
pub mod restore;
#[cfg(test)]
mod restore_tests;
pub(crate) mod result_box;
#[cfg(test)]
mod result_box_tests;
pub(crate) mod run;
pub(crate) mod startup;
pub(crate) use startup::Startup;
mod new_conversation;
#[cfg(test)]
mod new_conversation_tests;
pub(crate) mod select_keys;
#[cfg(test)]
mod selection_tests;
pub mod service_conversations;
#[cfg(test)]
mod service_conversations_tests;
pub(crate) mod session_lifecycle;
pub(crate) mod session_manager;
pub(crate) mod session_subagents;
pub(crate) mod session_trajectory;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod startup_tests;
#[cfg(test)]
mod sync_handlers_tests;
pub(crate) mod tabs;
#[cfg(test)]
mod tabs_tests;
pub(crate) mod term_events;
#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod transcript;
pub(crate) mod ui_state;
pub(crate) mod view_host;
pub(crate) mod voice;
pub mod window_state;

use std::path::PathBuf;
use std::sync::Arc;

use sven_bootstrap::Config;
use sven_frontend::TuiConfig;
use sven_mcp_client::McpManager;
use sven_tools_agent::QuestionRequest;
use sven_vocab::{AgentMode, ApprovalMode};
use tokio::sync::mpsc;

use sven_bootstrap::OutputBufferStore;

use crate::commands::{CommandRegistry, CompletionManager};

pub(crate) use agent_conn::AgentConn;
pub(crate) use chat_state::ChatState;
pub(crate) use input_state::{EditState, InputState};
pub(crate) use layout_cache::{LayoutCache, SplitPrefs};
pub(crate) use nvim_state::NvimState;
pub(crate) use queue_state::QueueState;
pub(crate) use session_manager::SessionManager;
pub(crate) use ui_state::UiState;

// ── Public types (re-exported from sven-frontend for cross-frontend sharing) ───

pub use sven_frontend::{ModelDirective, QueuedMessage};

/// The agent the UI talks to, in place of the local session it starts by
/// default: given the UI's requests, a sender for its events and one for the
/// questions it asks the person (a tool call's permission among them), it
/// runs until the requests end. How a conversation running elsewhere is
/// shown (`sven rc attach --tui`).
pub type AgentTask = Box<
    dyn FnOnce(
            mpsc::Receiver<crate::agent::AgentRequest>,
            mpsc::Sender<sven_machines::AgentEvent>,
            mpsc::Sender<QuestionRequest>,
        ) -> futures::future::BoxFuture<'static, ()>
        + Send,
>;

/// Options passed when constructing the TUI app.
pub struct AppOptions {
    pub mode: AgentMode,
    pub initial_prompt: Option<String>,
    pub no_nvim: bool,
    pub model_override: Option<String>,
    /// Combined load+output ATIF trace path (`--trace`), or the output-only
    /// path (`--output-trace`). Loaded and saved as a native ATIF `Trajectory`
    /// document (`trace_session::load_session_from` /
    /// `atif::persist::write_trajectory_atomic`) - this is now the ONE
    /// session-persistence path for the TUI; there is no separate YAML/JSONL
    /// branch. `--resume <id>` resolves to this same field (see
    /// `src/run/tui.rs`) rather than a separate history-loading path.
    pub trace_path: Option<PathBuf>,
    /// Load-only ATIF trace path (`--load-trace`).
    pub load_trace_path: Option<PathBuf>,
    /// Open the `/resume` session picker at startup (bare `--resume`, no id).
    pub open_resume_picker: bool,
    /// Whether the agent's tool calls wait for the user's approval
    /// (`--approval`); every session of this TUI runs under it.
    pub approval: ApprovalMode,
    /// The agent to talk to instead of a local session; none for a local one.
    pub agent_task: Option<AgentTask>,
    /// What the command line says about the requests every local session of
    /// this TUI sends (appended system text, sampling, the run's time limit).
    pub launch: sven_frontend::agent::SessionLaunch,
    /// Set on every key press, paste and mouse action: the person's use of
    /// the UI, which the presence this CLI reports to its server carries
    /// (`sven_remote::presence`). None without presence.
    pub presence_activity: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// Draw without colours (`NO_COLOR`): text and emphasis only.
    pub no_color: bool,
    /// Running inside tmux (`TMUX`): a copy is sent in tmux's form
    /// (SL-SPEC-012 CPY-2).
    pub in_tmux: bool,
    /// What the terminal starts from and where its windows are kept; none
    /// keeps none (SL-SPEC-012 13.2, RST-15).
    pub windows: Option<crate::app::restore::WindowsStart>,
    /// What the status bar says of the record: `shared` (with the server
    /// signed in to) or `local`; none says nothing (SL-SPEC-004 SEC-3).
    pub record: Option<String>,
    /// The service sven is signed in to, as the attachment picker asks it;
    /// none when it is not signed in (SL-SPEC-012 ATT-2).
    pub attach_service: Option<crate::app::attach_service::SharedAttachService>,
    /// The account's conversations on the server sven is signed in to, for
    /// the library; none when it is not signed in (SL-SPEC-004 TUI-26).
    pub service_conversations:
        Option<crate::app::service_conversations::SharedServiceConversations>,
    /// A conversation of the server to start attached to (`sven rc attach
    /// --tui`): the first session is it, as when the library opens it.
    pub open_server_conversation: Option<crate::app::service_conversations::ServiceConversation>,
    /// What a person does on another surface for the sessions this terminal
    /// records (SL-SPEC-004 TUI-28); none without recording.
    pub from_elsewhere:
        Option<tokio::sync::mpsc::UnboundedReceiver<crate::app::elsewhere::FromElsewhere>>,
}

/// A block of text for the pager, with an address the person can copy with
/// `y` (a sign-in link, which the pager cuts at the screen's edge).
#[derive(Debug, Clone)]
pub(crate) struct Notice {
    pub text: String,
    pub copy: Option<String>,
}

// ── App ───────────────────────────────────────────────────────────────────────

/// The top-level TUI application state.
pub struct App {
    // ── Persistent configuration ──────────────────────────────────────────────
    pub(crate) config: Arc<Config>,
    /// The interactive UI's own section of the configuration file.
    pub(crate) tui_config: TuiConfig,
    /// The key map of the person's profile and overrides (KEY-1).
    pub(crate) keymap: crate::keymap::Keymap,
    /// Every kind of view, by its registered name (SL-SPEC-012 REG-1).
    pub(crate) views: crate::windows::registry::ViewRegistry,
    /// The panes of the screen and the view in each (SL-SPEC-012); the
    /// chat is the first.
    pub(crate) tab: crate::windows::tab::Tab,
    /// The tabs that do not show, and which one does (SL-SPEC-012 W3).
    pub(crate) tabs: crate::windows::tabs::Tabs,
    /// The layout applied last: where `C-w Space` goes on from (LAY-6).
    pub(crate) last_layout: Option<String>,
    /// The write of a saved layout to the configuration file, while it runs.
    pub(crate) layout_write: Option<tokio::task::JoinHandle<Result<String, String>>>,
    /// The transcripts of restored conversations not yet in use, read for
    /// the chat panes that keep them (RST-13); the session's own state is
    /// read again when it is put in use, so its agent has its history.
    pub(crate) chat_previews:
        std::collections::HashMap<sven_session_store::SessionId, crate::app::chat_state::ChatState>,
    /// What the terminal starts from, until `run` takes it (RST-9).
    pub(crate) windows_start: Option<crate::app::restore::WindowsStart>,
    /// Where the window state is kept; none keeps none (RST-15).
    pub(crate) window_store: Option<crate::app::window_state::WindowStore>,
    /// The window state last sent to be written.
    pub(crate) window_written: Option<crate::app::window_state::WindowState>,
    /// The task that writes the window state off the drawing task.
    pub(crate) window_writer: Option<(
        tokio::sync::watch::Sender<Option<crate::app::window_state::WindowState>>,
        tokio::task::JoinHandle<()>,
    )>,
    /// Work sent off the drawing task and its answers (SL-SPEC-012 RSP-3).
    pub(crate) background: crate::app::view_host::Background,
    /// The directory sven works in: where a changed file's path is read.
    pub(crate) workdir: PathBuf,
    /// A view `run` opens before the first frame (`--resume` with no id
    /// opens the library).
    pub(crate) open_on_start: Option<&'static str>,
    /// Each session's interaction model (ADR 0011), fed the events the
    /// session sends and the person's own messages: what the status line,
    /// the attention bar and the work views draw.
    pub(crate) models:
        std::collections::HashMap<sven_session_store::SessionId, sven_interaction::Model>,
    /// The conversations whose loop opened the work view by itself once
    /// (TRM-2): it is not opened again for them.
    pub(crate) loop_view_opened: std::collections::HashSet<sven_session_store::SessionId>,
    /// Whether tool calls wait for the user's approval (`--approval`).
    pub(crate) approval: ApprovalMode,
    /// Taken by `run` in place of the local session, when set.
    pub(crate) agent_task: Option<AgentTask>,
    /// Given to every local session this TUI starts.
    pub(crate) launch: sven_frontend::agent::SessionLaunch,
    /// [`AppOptions::record`].
    pub(crate) record: Option<String>,
    /// See [`AppOptions::presence_activity`].
    pub(crate) presence_activity: Option<Arc<std::sync::atomic::AtomicBool>>,
    /// See [`AppOptions::attach_service`].
    pub(crate) attach_service: Option<crate::app::attach_service::SharedAttachService>,
    /// See [`AppOptions::service_conversations`].
    pub(crate) service_conversations:
        Option<crate::app::service_conversations::SharedServiceConversations>,
    /// What the session build still holds back (RSP-11).
    pub(crate) startup: Startup,
    /// See [`AppOptions::from_elsewhere`].
    pub(crate) from_elsewhere:
        Option<tokio::sync::mpsc::UnboundedReceiver<crate::app::elsewhere::FromElsewhere>>,
    pub(crate) session: crate::state::SessionState,
    pub(crate) command_registry: Arc<CommandRegistry>,
    pub(crate) completion_manager: CompletionManager,
    pub(crate) shared_skills: sven_workspace::SharedSkills,
    pub(crate) shared_agents: sven_workspace::SharedAgents,
    /// Shared tool snapshot - populated by the runtime builder after the local
    /// tool registry is built.
    pub(crate) shared_tools: sven_tool_registry::SharedTools,
    /// MCP manager - populated after the agent is built; `None` until then.
    /// Used by `/mcp` to display server status.
    pub(crate) mcp_manager: Option<Arc<McpManager>>,
    /// The MCP prompts, commands of the catalog once the McpManager connects
    /// and lists them (SL-SPEC-011 D-04).
    pub(crate) prompt_commands: catalog::PromptCommands,
    /// The number of the catalog generation `command_registry` holds.
    pub(crate) catalog_number: u64,
    /// The project the session's definitions are discovered in.
    pub(crate) project_root: Option<std::path::PathBuf>,
    /// Tool display registry - set by the runtime builder after the registry is built.
    /// Used for chat view (collapsed summary, display name) when present.
    pub(crate) shared_tool_displays: sven_tool_registry::SharedToolDisplays,
    /// Set to `true` after a tool call completes - triggers a terminal-state
    /// recovery pass before the next draw.
    pub(crate) needs_terminal_recover: bool,
    /// A file to open in the person's editor at a line, before the next
    /// frame (the changes view's `e`).
    pub(crate) pending_editor: Option<(std::path::PathBuf, usize)>,
    /// Draw without colours (`AppOptions::no_color`).
    pub(crate) no_color: bool,
    /// [`AppOptions::in_tmux`].
    pub(crate) in_tmux: bool,
    /// What the clipboard was sent, in a test (`chat_ops::copy_text`).
    #[cfg(test)]
    pub(crate) clipboard_log: Vec<String>,
    /// The latest live frames, for the activity view.
    pub(crate) recent_frames: crate::app::record_view::RecentFrames,
    /// Shared output buffer store - also held by the agent's `TaskTool` so that
    /// the TUI can display live subprocess buffer status via `/context` or `/peers`.
    pub(crate) buffer_store: Arc<tokio::sync::Mutex<OutputBufferStore>>,

    // ── Grouped sub-state ─────────────────────────────────────────────────────
    pub(crate) chat: ChatState,
    pub(crate) input: InputState,
    pub(crate) edit: EditState,
    pub(crate) queue: QueueState,
    pub(crate) ui: UiState,
    pub(crate) agent: AgentConn,
    pub(crate) nvim: NvimState,
    pub(crate) prefs: SplitPrefs,
    pub(crate) layout: LayoutCache,
    /// Multi-session manager - holds all chat sessions and the shared event mux.
    pub(crate) sessions: SessionManager,
    /// Path to the ATIF trajectory file for the current active session.
    pub(crate) session_path: Option<PathBuf>,
    /// Title of the current active chat session.
    pub(crate) chat_title: String,
    /// Shared question sender - cloned into every agent task so that question
    /// requests from all sessions are routed through the single `question_rx`
    /// in `run()`.  `None` before `run()` is called (e.g. in tests).
    pub(crate) question_tx: Option<mpsc::Sender<QuestionRequest>>,
    /// Receives the id of a question its asker withdrew (see
    /// `overlay::question::watch_withdrawal`).
    pub(crate) question_withdrawn_tx: Option<mpsc::Sender<String>>,
    /// Sender for toast notifications from background tasks (e.g. OAuth auth).
    /// `None` before `run()` is called.
    pub(crate) toast_tx: Option<mpsc::Sender<crate::ui::toast::Toast>>,
    /// Sender for a notice from a background task, shown in the pager as an
    /// immediate notice is: for text a toast's one line cannot hold (an
    /// address to open). `None` before `run()` is called.
    pub(crate) notice_tx: Option<mpsc::Sender<Notice>>,
    /// The voice dictation in progress, if any (Ctrl+G).
    pub(crate) voice: crate::voice::VoiceState,
}
