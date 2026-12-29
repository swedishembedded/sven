// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Slash command system for Sven frontends.
//!
//! Commands are invoked by typing `/command [args]` in the input box.
//! The system is extensible: built-in commands are registered at startup;
//! skill files, subagents, and MCP prompts extend the registry at runtime.
//!
//! This crate is shared by every sven frontend (currently `sven-tui`, via
//! `sven_frontend`'s `pub use sven_commands as commands` compatibility
//! re-export). It knows nothing about how any particular frontend renders a
//! command's effects — see [`CommandResult`] / [`ImmediateAction`].

pub mod builtin;
pub mod catalog;
pub mod completion;
pub mod mcp;
pub mod parser;
pub mod registry;
pub mod skill;

pub use completion::{CompletionItem, Light};
pub use parser::{parse, ParsedCommand};
pub use registry::{CommandRegistry, CompletionManager};

use sven_mcp_client::McpServers;
use sven_model_drivers::Providers;
use sven_vocab::AgentMode;

// ── Inspector kind ────────────────────────────────────────────────────────────

/// Identifies which inspector view to open.
///
/// Used by `ImmediateAction::OpenInspector` to select the content rendered
/// in the TUI's full-screen inspector overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorKind {
    Skills,
    Subagents,
    Peers,
    Context,
    Tools,
    Mcp,
}

impl InspectorKind {
    /// Header title for the inspector.
    pub fn title(self) -> &'static str {
        match self {
            InspectorKind::Skills => "SKILLS",
            InspectorKind::Subagents => "SUBAGENTS",
            InspectorKind::Peers => "PEERS",
            InspectorKind::Context => "CONTEXT",
            InspectorKind::Tools => "TOOLS",
            InspectorKind::Mcp => "MCP SERVERS",
        }
    }
}

// ── Context ───────────────────────────────────────────────────────────────────

/// Context passed to commands when generating completions.
pub struct CommandContext<'a> {
    /// The named providers of the `providers:` section.
    pub providers: &'a Providers,
    /// The servers of the `mcp_servers:` section.
    pub mcp_servers: &'a McpServers,
    pub current_model_provider: String,
    pub current_model_name: String,
}

// ── Results ───────────────────────────────────────────────────────────────────

/// The effect(s) a command wants to produce when executed.
#[derive(Debug, Default)]
pub struct CommandResult {
    pub model_override: Option<String>,
    pub mode_override: Option<AgentMode>,
    pub message_to_send: Option<String>,
    pub immediate_action: Option<ImmediateAction>,
}

/// Side-effects that must be handled by the app immediately (before queuing).
#[derive(Debug)]
pub enum ImmediateAction {
    Quit,
    Abort,
    RefreshSkills,
    ClearChat,
    /// `/compact`: summarise the conversation now, whether or not the
    /// context is nearly full.
    Compact,
    NewConversation,
    /// `/new --on [place]`: a new conversation that every surface shows,
    /// started in `place` (`here`, or a place the server lists); with no
    /// place, list them (SL-SPEC-004 TUI-27).
    NewConversationOn {
        place: Option<String>,
    },
    /// `/resume`: open the full-screen session picker so the user can reload
    /// a saved conversation. Payload-free - the frontend lists sessions
    /// itself (`sven_session_store::list_all_sessions`), keeping this crate
    /// free of a session-store dependency.
    OpenSessionPicker,
    /// `/attach`: open the attachment picker (SL-SPEC-012 ATT-1).
    OpenAttachPicker,
    /// `/model` without an argument: open the model picker, the menu of every
    /// model the person can use (SL-SPEC-004 TUI-24).
    OpenModelPicker,
    OpenInspector {
        kind: InspectorKind,
    },
    /// Act on a configured MCP server (`/mcp auth|logout|enable|disable|remove`).
    Mcp {
        server: String,
        action: McpAction,
    },
    /// Add an MCP server and connect it
    /// (`/mcp add [--local] <name> <url | command args...>`): to the
    /// signed-in account for a plain address, else to the user's
    /// configuration file. `local` keeps it on this machine either way.
    McpAdd {
        server: String,
        target: Vec<String>,
        local: bool,
    },
    /// Surface a block of text to the user as a notice (shown in the
    /// frontend's pager), rather than sending it to the agent as a message.
    Notice {
        text: String,
    },
    /// `/think-limit <args>`: set (`Some`) or clear (`None`, reverting to the
    /// `agent.max_thinking_tokens`/`agent.thinking_timeout_secs` config
    /// values) the process-wide thinking-loop watchdog override
    /// (`sven_turn::stream_turn::set_thinking_budget_override`). Live for
    /// every session/subagent in this process starting with the next turn -
    /// no session rebuild needed, unlike `/model`.
    SetThinkingBudget(Option<sven_turn::ThinkingBudget>),
    /// `/goal ...`: hand this to the session's kernel
    /// (`SessionController::goal`); its answer arrives as `GoalUpdated`.
    Goal(sven_vocab::goal::GoalCommand),
    /// `/goal` alone: show the goal the surface last heard of.
    ShowGoal,
    /// `/report [note]`: mark the conversation for diagnosis with the
    /// person's note (`SessionController::report`).
    Report {
        note: String,
    },
    /// `/share`: share this session with the server the person is signed in
    /// to, with its full history (SL-SPEC-004 TUI-33): the surface asks the
    /// session's launch to record it from its first entry.
    Share,
}

/// What `/mcp` does to a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpAction {
    /// Sign in in the browser.
    SignIn,
    /// Forget the sign-in.
    SignOut,
    /// Connect it and offer its tools, for this session.
    Enable,
    /// Disconnect it and withdraw its tools, for this session.
    Disable,
    /// Remove it from the user's configuration and disconnect it.
    Remove,
}

// ── Trait ─────────────────────────────────────────────────────────────────────

/// A slash command that can be invoked from the input box.
pub trait SlashCommand: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;

    fn complete(
        &self,
        arg_index: usize,
        partial: &str,
        ctx: &CommandContext,
    ) -> Vec<CompletionItem>;

    fn execute(&self, args: Vec<String>) -> CommandResult;
}

// ── Dispatch helper ───────────────────────────────────────────────────────────

/// The command name and arguments `input` invokes; `None` when it is no
/// slash command. Whether any registry holds that name is the caller's to
/// find out.
#[must_use]
pub fn invocation(input: &str) -> Option<(String, Vec<String>)> {
    match parse(input) {
        ParsedCommand::Complete { command, args } => Some((command, args)),
        ParsedCommand::PartialCommand { partial } => Some((partial, vec![])),
        ParsedCommand::CompletingArgs { command, .. } => {
            let args = parser::tokenise(&input[1..]).into_iter().skip(1).collect();
            Some((command, args))
        }
        ParsedCommand::NotCommand => None,
    }
}

/// Dispatch `input` as a slash command against `registry`.
pub fn try_dispatch(input: &str, registry: &CommandRegistry) -> Option<(String, CommandResult)> {
    let (name, args) = invocation(input)?;
    let command = registry.get(&name)?;
    Some((name, command.execute(args)))
}

// ── Dispatch integration tests ────────────────────────────────────────────────

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    fn registry() -> CommandRegistry {
        CommandRegistry::with_builtins()
    }

    #[test]
    fn model_no_trailing_space_sets_override() {
        let (name, result) = try_dispatch("/model gpt-4o", &registry()).unwrap();
        assert_eq!(name, "model");
        assert_eq!(result.model_override.as_deref(), Some("gpt-4o"));
    }

    #[test]
    fn model_with_trailing_space_sets_override() {
        let (_, result) = try_dispatch("/model gpt-4o ", &registry()).unwrap();
        assert_eq!(result.model_override.as_deref(), Some("gpt-4o"));
    }

    #[test]
    fn model_provider_slash_model_no_trailing_space() {
        let (_, result) = try_dispatch("/model anthropic/claude-opus-4-6", &registry()).unwrap();
        assert_eq!(
            result.model_override.as_deref(),
            Some("anthropic/claude-opus-4-6")
        );
    }

    #[test]
    fn mode_research_no_trailing_space() {
        let (name, result) = try_dispatch("/mode research", &registry()).unwrap();
        assert_eq!(name, "mode");
        assert_eq!(result.mode_override, Some(AgentMode::Research));
    }

    #[test]
    fn mode_plan_with_trailing_space() {
        let (_, result) = try_dispatch("/mode plan ", &registry()).unwrap();
        assert_eq!(result.mode_override, Some(AgentMode::Plan));
    }

    #[test]
    fn mode_agent_no_trailing_space() {
        let (_, result) = try_dispatch("/mode agent", &registry()).unwrap();
        assert_eq!(result.mode_override, Some(AgentMode::Agent));
    }

    #[test]
    fn mode_invalid_value_returns_no_override() {
        let (_, result) = try_dispatch("/mode invalid_mode", &registry()).unwrap();
        assert!(result.mode_override.is_none());
    }

    #[test]
    fn quit_no_trailing_space_triggers_quit() {
        let (name, result) = try_dispatch("/quit", &registry()).unwrap();
        assert_eq!(name, "quit");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::Quit)
        ));
    }

    #[test]
    fn clear_no_trailing_space_triggers_clear() {
        let (name, result) = try_dispatch("/clear", &registry()).unwrap();
        assert_eq!(name, "clear");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::ClearChat)
        ));
    }

    #[test]
    fn abort_no_trailing_space_triggers_abort() {
        let (name, result) = try_dispatch("/abort", &registry()).unwrap();
        assert_eq!(name, "abort");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::Abort)
        ));
    }

    #[test]
    fn skills_triggers_open_inspector_skills() {
        let (name, result) = try_dispatch("/skills", &registry()).unwrap();
        assert_eq!(name, "skills");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::OpenInspector {
                kind: InspectorKind::Skills
            })
        ));
    }

    #[test]
    fn resume_triggers_open_session_picker() {
        let (name, result) = try_dispatch("/resume", &registry()).unwrap();
        assert_eq!(name, "resume");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::OpenSessionPicker)
        ));
    }

    #[test]
    fn mcp_auth_triggers_mcp_auth_action() {
        let (name, result) = try_dispatch("/mcp auth atlassian-mcp", &registry()).unwrap();
        assert_eq!(name, "mcp");
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::Mcp { ref server, action: McpAction::SignIn }) if server == "atlassian-mcp"
        ));
        for (line, wanted) in [
            ("/mcp logout docs", McpAction::SignOut),
            ("/mcp enable docs", McpAction::Enable),
            ("/mcp disable docs", McpAction::Disable),
            ("/mcp remove docs", McpAction::Remove),
        ] {
            let (_, result) = try_dispatch(line, &registry()).unwrap();
            assert!(
                matches!(result.immediate_action, Some(ImmediateAction::Mcp { ref server, action }) if server == "docs" && action == wanted),
                "{line}"
            );
        }
        let (_, result) =
            try_dispatch("/mcp add docs https://mcp.example.com/mcp", &registry()).unwrap();
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::McpAdd { ref server, ref target, local: false }) if server == "docs" && target == &["https://mcp.example.com/mcp"]
        ));
    }

    #[test]
    fn mcp_add_local_keeps_the_server_on_this_machine() {
        for line in [
            "/mcp add --local docs https://mcp.example.com/mcp",
            "/mcp add docs --local https://mcp.example.com/mcp",
        ] {
            let (_, result) = try_dispatch(line, &registry()).unwrap();
            assert!(
                matches!(
                    result.immediate_action,
                    Some(ImmediateAction::McpAdd { ref server, ref target, local: true })
                        if server == "docs" && target == &["https://mcp.example.com/mcp"]
                ),
                "{line}"
            );
        }
        // A stdio command's own `--local` is the command's.
        let (_, result) = try_dispatch("/mcp add tool npx --local", &registry()).unwrap();
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::McpAdd { ref target, local: false, .. }) if target == &["npx", "--local"]
        ));
    }

    #[test]
    fn regular_text_returns_none() {
        assert!(try_dispatch("hello world", &registry()).is_none());
    }

    #[test]
    fn unknown_command_returns_none() {
        assert!(try_dispatch("/nonexistent gpt-4o", &registry()).is_none());
    }
}
