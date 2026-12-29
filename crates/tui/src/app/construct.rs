// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `App` construction: turns [`AppOptions`] (parsed CLI flags, optionally a
//! loaded ATIF trajectory) into a fully-initialized [`App`], plus the
//! ATIF-record-to-chat-segment conversion it needs to replay loaded history.

use std::sync::Arc;

use sven_bootstrap::OutputBufferStore;
use tracing::debug;

use crate::{
    app::{
        agent_conn::AgentConn,
        chat_state::ChatState,
        input_state::{EditState, InputState},
        layout_cache::LayoutCache,
        nvim_state::NvimState,
        queue_state::QueueState,
        session_manager::{SessionEntry, SessionManager},
        ui_state::UiState,
        App, AppOptions, Startup,
    },
    chat::segment::ChatSegment,
    commands::CompletionManager,
};

impl App {
    /// The app for `settings` and `opts`.
    ///
    /// # Errors
    ///
    /// `tui.keys` names an unknown profile, scope, key or action, or its
    /// bindings conflict (KEY-3); the message names both bindings.
    pub fn new(settings: sven_frontend::Settings, opts: AppOptions) -> Result<Self, String> {
        let sven_frontend::Settings {
            runtime: config,
            tui: tui_config,
        } = settings;
        let keymap = crate::keymap::Keymap::new(
            crate::keymap::Profile::named(&tui_config.keys.profile)?,
            &tui_config.keys.bind,
        )?;
        let config = Arc::new(config);
        // ── Load an ATIF trajectory (if --trace / --load-trace was given) ──────
        // `--trace PATH` is both the load source and the sync-after-every-turn
        // save target; `--load-trace PATH` alone only seeds history (matching
        // the headless runner's "load doesn't imply write-back" convention -
        // see `CiOptions::load_trace`'s doc comment). `--resume <id>` resolves
        // to `trace_path` before this point (see `src/run/tui.rs`), so it
        // needs no separate handling here.
        let trace_load_path = opts
            .trace_path
            .clone()
            .or_else(|| opts.load_trace_path.clone());
        let mut loaded_trajectory: Option<atif::Trajectory> = None;
        let initial_segments: Vec<ChatSegment> = if let Some(ref path) = trace_load_path {
            if path.exists() {
                match sven_session_store::load_session_from(path) {
                    Ok(mut trajectory) => {
                        // A run of it cut off mid-turn: its cut-off calls are
                        // answered as interrupted and the person is told.
                        let interrupted = sven_frontend::inflight::reopen_interrupted(
                            path,
                            &mut trajectory.steps,
                        );
                        let mut segs: Vec<ChatSegment> =
                            sven_session_store::steps_to_conversation_records(&trajectory.steps)
                                .into_iter()
                                .filter_map(conversation_record_to_chat_segment)
                                .collect();
                        segs.extend(interrupted.map(ChatSegment::Error));
                        loaded_trajectory = Some(trajectory);
                        segs
                    }
                    Err(e) => {
                        debug!("failed to load ATIF trajectory {}: {e}", path.display());
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        };

        let initial_model_cfg = if let Some(ref mo) = opts.model_override {
            config.resolve_model(mo)
        } else {
            config.model.clone()
        };

        let project_root = sven_workspace::find_project_root().ok();
        let (registry, found) = super::catalog::build(
            project_root.as_deref(),
            &super::catalog::PromptCommands::default(),
            false,
            1,
        );
        let shared_skills = sven_workspace::SharedSkills::new(found.skills);
        let shared_agents = sven_workspace::SharedAgents::new(found.agents);
        let registry = Arc::new(registry);
        let completion_manager = CompletionManager::new(registry.clone());

        let mut chat = ChatState::new();
        chat.set_segments(initial_segments);

        let buffer_store = Arc::new(tokio::sync::Mutex::new(OutputBufferStore::new()));
        let shared_tools = sven_tool_registry::SharedTools::empty();
        let shared_tool_displays = sven_tool_registry::SharedToolDisplays::new();

        // ── Session manager initialization ────────────────────────────────────
        let (mut session_manager, mut initial_session_entry) = SessionManager::new();
        // If we loaded a trajectory, restore its title/status/timestamps into
        // the initial session entry so the sidebar shows the correct metadata.
        if let Some(ref trajectory) = loaded_trajectory {
            // Adopt the trajectory's own `session_id` rather than the fresh id
            // `SessionManager::new()` just generated. `SessionEntry::to_trajectory`
            // always writes `self.id` back into `trajectory.session_id` on the
            // next save; keeping a different in-memory id here would silently
            // rewrite the loaded file's `session_id` away from its filename on
            // the very first save, after which `list_sessions` (keyed on
            // `header.session_id`) and `session_path(session_id)` no longer
            // agree on which file this session lives in.
            let restored_id = trajectory
                .session_id
                .clone()
                .map(sven_session_store::SessionId::from_string)
                .unwrap_or_else(|| initial_session_entry.id.clone());
            initial_session_entry =
                SessionEntry::from_trajectory_into(trajectory, restored_id, None, false);
        }
        // `sven rc attach --tui`: the first session is the server's
        // conversation, as when the library opens it (TUI-26).
        let server_start = opts.open_server_conversation.is_some();
        if let Some(c) = opts.open_server_conversation.clone() {
            initial_session_entry = crate::app::session_manager::session_entry_from_unified(
                crate::app::service_conversations::library_entry(c),
                None,
            );
        }
        // The prompt the command line gives is not the person's typing; every
        // later user turn is.
        let given = usize::from(opts.initial_prompt.is_some());
        initial_session_entry
            .user_origins
            .extend(std::iter::repeat_n(None, given));
        let active_session_id = initial_session_entry.id.clone();
        // The first session took another id (a loaded trajectory's own, or the
        // server's conversation): the manager names it as the one in use.
        if session_manager.active_id != active_session_id {
            let blank =
                std::mem::replace(&mut session_manager.active_id, active_session_id.clone());
            session_manager.display_order.retain(|id| *id != blank);
        }
        // `--trace PATH` is kept in sync after every turn; `--load-trace`-only
        // (or no flag at all) falls back to the canonical per-session path.
        let initial_session_path =
            opts.trace_path
                .clone()
                .filter(|_| !server_start)
                .or_else(|| {
                    // A conversation of the server keeps no file here.
                    if server_start {
                        return None;
                    }
                    sven_session_store::ensure_session_dir()
                        .ok()
                        .map(|dir| dir.join(format!("{}.json", active_session_id)))
                });

        // Register the initial session entry (without stored_chat - App.chat IS the chat).
        session_manager.register(initial_session_entry);

        // Load previously saved sessions from disk into the sidebar.
        session_manager.load_from_disk();

        // Ensure the new chat created at startup stays at the top of the list.
        session_manager.promote_to_top(&active_session_id);

        // Do not auto-restore the most recent session on fresh startup.
        // Start with a clean, new chat buffer. The first user message will
        // create a new chat entry as usual.
        let chat_title = loaded_trajectory
            .as_ref()
            .and_then(sven_session_store::SvenSessionMeta::from_trajectory)
            .map(|m| m.title)
            // A session started with a prompt is named after it here, so
            // that no model request but the agent's own is made for a title.
            .or_else(|| {
                opts.initial_prompt
                    .as_deref()
                    .map(sven_session_store::make_title)
            })
            .unwrap_or_else(|| "New chat".to_string());

        let mut app = Self {
            config,
            tui_config,
            keymap,
            models: std::collections::HashMap::new(),
            loop_view_opened: std::collections::HashSet::new(),
            approval: opts.approval,
            agent_task: opts.agent_task,
            launch: opts.launch,
            record: opts.record,
            presence_activity: opts.presence_activity,
            attach_service: opts.attach_service,
            service_conversations: opts.service_conversations,
            from_elsewhere: opts.from_elsewhere,
            startup: Startup::default(),
            no_color: opts.no_color,
            in_tmux: opts.in_tmux,
            #[cfg(test)]
            clipboard_log: Vec::new(),
            session: crate::state::SessionState::new(initial_model_cfg, opts.mode),
            command_registry: registry,
            completion_manager,
            shared_skills,
            shared_agents,
            shared_tools,
            shared_tool_displays,
            mcp_manager: None,
            prompt_commands: super::catalog::PromptCommands::default(),
            catalog_number: 1,
            project_root: project_root.clone(),
            needs_terminal_recover: false,
            pending_editor: None,
            recent_frames: Default::default(),
            buffer_store,
            chat,
            input: InputState::new(),
            edit: EditState::new(),
            queue: QueueState::new(),
            ui: UiState::new(),
            views: crate::views::registry(),
            tab: crate::windows::tab::Tab::new(crate::views::chat::ChatView::boxed()),
            tabs: crate::windows::tabs::Tabs::new(),
            background: crate::app::view_host::Background::new(),
            workdir: std::env::current_dir().unwrap_or_default(),
            open_on_start: None,
            last_layout: None,
            layout_write: None,
            chat_previews: std::collections::HashMap::new(),
            windows_start: opts.windows,
            window_store: None,
            window_written: None,
            window_writer: None,
            agent: AgentConn::new(),
            nvim: NvimState::new(opts.no_nvim),
            prefs: crate::app::layout_cache::SplitPrefs::new(),
            layout: LayoutCache::new(),
            sessions: session_manager,
            session_path: initial_session_path,
            chat_title,
            question_tx: None,
            question_withdrawn_tx: None,
            toast_tx: None,
            notice_tx: None,
            voice: crate::voice::VoiceState::default(),
        };

        if let Some(prompt) = opts.initial_prompt {
            app.queue
                .messages
                .push_back(crate::QueuedMessage::plain(prompt));
        }

        // Bare `--resume` (no id): open the session picker immediately instead
        // of starting a normal empty chat - mirrors the `/resume` slash-command
        // handler in `submit.rs`.
        if opts.open_resume_picker {
            app.open_on_start = Some("library");
        }
        for warning in app.keymap.warnings() {
            app.ui.push_toast(crate::ui::toast::Toast::info(warning));
        }
        app.say_refused_layouts();
        Ok(app)
    }
}

// ── ConversationRecord ⇄ ChatSegment ────────────────────────────────────────

/// Convert one full-fidelity [`sven_session_store::ConversationRecord`] (as produced
/// by [`sven_session_store::steps_to_conversation_records`] from a loaded ATIF
/// trajectory) into a [`ChatSegment`], dropping system messages (the agent
/// always regenerates its own system prompt at runtime).
pub(crate) fn conversation_record_to_chat_segment(
    record: sven_session_store::ConversationRecord,
) -> Option<ChatSegment> {
    match record {
        sven_session_store::ConversationRecord::Message(m) => {
            if m.role == sven_model::Role::System {
                None
            } else {
                Some(ChatSegment::Message(m))
            }
        }
        sven_session_store::ConversationRecord::Thinking { content } => {
            Some(ChatSegment::Thinking { content })
        }
        sven_session_store::ConversationRecord::ContextCompacted {
            tokens_before,
            tokens_after,
            strategy,
            turn,
        } => {
            use sven_machines::CompactionStrategyUsed;
            let strategy = match strategy.as_deref() {
                Some("emergency") => CompactionStrategyUsed::Emergency,
                Some("narrative") => CompactionStrategyUsed::Narrative,
                Some("structured") => CompactionStrategyUsed::Structured,
                _ => CompactionStrategyUsed::Fork,
            };
            Some(ChatSegment::ContextCompacted {
                tokens_before,
                tokens_after,
                strategy,
                turn: turn.unwrap_or(0),
                summary: None,
            })
        }
    }
}
