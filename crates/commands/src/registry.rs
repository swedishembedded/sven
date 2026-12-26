// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Command registry: central store for all registered slash commands, and
//! the completion of what is typed against it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use sven_workspace::{AgentInfo, SkillInfo};

use crate::completion::{filter_and_rank, CompletionItem};
use crate::{CommandContext, ParsedCommand, SlashCommand};

/// The built-in commands a session driven from elsewhere (`sven rc`) can
/// carry out whole: none needs a terminal, and none changes what the
/// controlling side owns (the model is chosen there).
pub const REMOTE_BUILTINS: &[&str] = &["clear", "compact", "goal", "report"];

/// Central registry of all available slash commands.
pub struct CommandRegistry {
    commands: HashMap<String, Arc<dyn SlashCommand>>,
}

impl CommandRegistry {
    /// Create an empty registry.
    pub fn empty() -> Self {
        Self {
            commands: HashMap::new(),
        }
    }

    /// Create a registry pre-populated with all built-in commands.
    pub fn with_builtins() -> Self {
        use super::builtin;
        let mut reg = Self::empty();
        reg.register(Arc::new(builtin::abort::AbortCommand));
        reg.register(Arc::new(builtin::clear::ClearCommand));
        reg.register(Arc::new(builtin::compact::CompactCommand));
        reg.register(Arc::new(builtin::report::ReportCommand));
        reg.register(Arc::new(builtin::share::ShareCommand));
        reg.register(Arc::new(builtin::goal::GoalCommandHandler));
        reg.register(Arc::new(builtin::model::ModelCommand));
        reg.register(Arc::new(builtin::new::NewCommand));
        reg.register(Arc::new(builtin::provider::ProviderCommand));
        reg.register(Arc::new(builtin::mode::ModeCommand));
        reg.register(Arc::new(builtin::quit::QuitCommand));
        reg.register(Arc::new(builtin::refresh::RefreshCommand));
        reg.register(Arc::new(builtin::resume::ResumeCommand));
        reg.register(Arc::new(builtin::architect::ArchitectCommand));
        reg.register(Arc::new(builtin::inspect::SkillsCommand));
        reg.register(Arc::new(builtin::inspect::SubagentsCommand));
        reg.register(Arc::new(builtin::inspect::PeersCommand));
        reg.register(Arc::new(builtin::inspect::ContextCommand));
        reg.register(Arc::new(builtin::inspect::ToolsCommand));
        reg.register(Arc::new(builtin::inspect::McpCommand));
        reg.register(Arc::new(builtin::think_limit::ThinkLimitCommand));
        reg
    }

    /// The commands a session driven from elsewhere offers in
    /// `project_root`: [`REMOTE_BUILTINS`], the project's and the user's own
    /// commands, and one per subagent.
    pub fn for_remote(project_root: Option<&Path>) -> Self {
        let builtins = Self::with_builtins();
        let mut reg = Self::empty();
        for name in REMOTE_BUILTINS {
            if let Some(command) = builtins.get(name) {
                reg.register(command);
            }
        }
        reg.register_commands(&sven_workspace::discover_commands(project_root));
        reg.register_agents(&sven_workspace::discover_agents(project_root));
        reg
    }

    /// Register a command.  Replaces any existing command with the same name.
    pub fn register(&mut self, cmd: Arc<dyn SlashCommand>) {
        self.commands.insert(cmd.name().to_string(), cmd);
    }

    /// Look up a command by exact name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn SlashCommand>> {
        self.commands.get(name).cloned()
    }

    /// Iterate over all registered commands in unspecified order.
    pub fn iter(&self) -> impl Iterator<Item = Arc<dyn SlashCommand>> + '_ {
        self.commands.values().cloned()
    }

    /// Return sorted list of command names.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.commands.keys().map(|s| s.as_str()).collect();
        names.sort_unstable();
        names
    }

    /// Register slash commands for all discovered user commands.
    pub fn register_commands(&mut self, commands: &[SkillInfo]) {
        for cmd in super::skill::make_command_slash_commands(commands) {
            self.register(Arc::new(cmd));
        }
    }

    /// Register slash commands for all discovered subagents.
    pub fn register_agents(&mut self, agents: &[AgentInfo]) {
        for cmd in super::skill::make_agent_slash_commands(agents) {
            self.register(Arc::new(cmd));
        }
    }
}

// ── Completion manager ────────────────────────────────────────────────────────

/// Manages completion generation for the active input.
pub struct CompletionManager {
    registry: Arc<CommandRegistry>,
}

impl CompletionManager {
    pub fn new(registry: Arc<CommandRegistry>) -> Self {
        Self { registry }
    }

    /// Generate completions for `parsed` in `ctx`.
    pub fn get_completions(
        &self,
        parsed: &ParsedCommand,
        ctx: &CommandContext,
    ) -> Vec<CompletionItem> {
        match parsed {
            ParsedCommand::NotCommand | ParsedCommand::Complete { .. } => vec![],

            ParsedCommand::PartialCommand { partial } => {
                let items: Vec<CompletionItem> = self
                    .registry
                    .iter()
                    .map(|cmd| {
                        CompletionItem::with_desc(
                            cmd.name(),
                            format!("/{}", cmd.name()),
                            cmd.description(),
                        )
                    })
                    .collect();
                filter_and_rank(items, partial)
            }

            ParsedCommand::CompletingArgs {
                command,
                arg_index,
                partial,
            } => match self.registry.get(command) {
                Some(cmd) => cmd.complete(*arg_index, partial, ctx),
                None => vec![],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_builtins_registers_core_commands() {
        let reg = CommandRegistry::with_builtins();
        assert!(reg.get("model").is_some());
        assert!(reg.get("provider").is_some());
        assert!(reg.get("mode").is_some());
        assert!(reg.get("quit").is_some());
        assert!(reg.get("abort").is_some());
        assert!(reg.get("clear").is_some());
        assert!(reg.get("compact").is_some());
        assert!(reg.get("think-limit").is_some());
    }

    #[test]
    fn names_returns_sorted_list() {
        let reg = CommandRegistry::with_builtins();
        let names = reg.names();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn a_remote_session_offers_what_it_can_run_and_the_projects_own_commands() {
        let project = tempfile::tempdir().unwrap();
        let commands = project.path().join(".sven/commands");
        std::fs::create_dir_all(&commands).unwrap();
        std::fs::write(
            commands.join("review-pr.md"),
            "---\ndescription: Review a pull request\n---\nReview it carefully.\n",
        )
        .unwrap();

        let reg = CommandRegistry::for_remote(Some(project.path()));
        assert!(reg.get("mode").is_none(), "no mode is chosen remotely");
        assert!(reg.get("clear").is_some());
        assert!(reg.get("compact").is_some());
        assert!(reg.get("goal").is_some(), "a goal is steered from anywhere");
        let custom = reg.get("review-pr").expect("the project's own command");
        assert_eq!(custom.description(), "Review a pull request");
        // Nothing that needs a terminal, nor the model, which the
        // controlling server chooses.
        for name in ["quit", "abort", "model", "context", "resume"] {
            assert!(reg.get(name).is_none(), "{name} is offered remotely");
        }
    }

    #[test]
    fn get_completions_offers_the_active_model_marked() {
        use sven_mcp_client::McpServers;
        use sven_model_drivers::Providers;

        let registry = Arc::new(CommandRegistry::with_builtins());
        let manager = CompletionManager::new(registry);

        let parsed = ParsedCommand::CompletingArgs {
            command: "model".to_string(),
            arg_index: 0,
            partial: "".to_string(),
        };
        let ctx = CommandContext {
            providers: &Providers::new(),
            mcp_servers: &McpServers::new(),
            current_model_provider: "openai".into(),
            current_model_name: "gpt-4o".into(),
        };
        let items = manager.get_completions(&parsed, &ctx);
        let current = items
            .iter()
            .find(|i| i.value == "openai/gpt-4o")
            .expect("the active model must be offered");
        assert!(
            current.display.starts_with('*'),
            "the active model must be marked: {}",
            current.display
        );
    }
}
