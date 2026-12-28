// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Command registry: central store for all registered slash commands, and
//! the completion of what is typed against it.

use std::collections::HashMap;
use std::sync::Arc;

/// The built-in commands a session driven from elsewhere (`sven rc`) can
/// carry out whole: none needs a terminal, and none changes what the
/// controlling side owns (the model is chosen there).
pub const REMOTE_BUILTINS: &[&str] = &["clear", "compact", "goal", "report"];

/// Names registered only as bare aliases, so iteration lists each command
/// once.
type Aliases = std::collections::HashSet<String>;
use crate::completion::{filter_and_rank, CompletionItem};
use crate::{CommandContext, ParsedCommand, SlashCommand};

/// Central registry of all available slash commands.
pub struct CommandRegistry {
    commands: HashMap<String, Arc<dyn SlashCommand>>,
    /// Names that are only a bare alias of a qualified one.
    aliases: Aliases,
    /// The catalog generation the registry was built from, when it was:
    /// completion then draws the catalog's menu.
    pub(crate) generation: Option<Arc<sven_catalog::Generation>>,
}

impl CommandRegistry {
    /// Create an empty registry.
    pub fn empty() -> Self {
        Self {
            commands: HashMap::new(),
            aliases: Aliases::new(),
            generation: None,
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
        reg.register(Arc::new(builtin::attach::AttachCommand));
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

    /// Register a command.  Replaces any existing command with the same name.
    pub fn register(&mut self, cmd: Arc<dyn SlashCommand>) {
        self.commands.insert(cmd.name().to_string(), cmd);
    }

    /// Look up a command by exact name.
    pub fn get(&self, name: &str) -> Option<Arc<dyn SlashCommand>> {
        self.commands.get(name).cloned()
    }

    /// Register `cmd` under `name`; an `alias` is a bare name of a command
    /// also registered under its qualified name, left out of iteration.
    pub fn register_as(&mut self, name: &str, cmd: Arc<dyn SlashCommand>, alias: bool) {
        if alias {
            self.aliases.insert(name.to_string());
        } else {
            self.aliases.remove(name);
        }
        self.commands.insert(name.to_string(), cmd);
    }

    /// Iterate over all registered commands in unspecified order, each
    /// once.
    pub fn iter(&self) -> impl Iterator<Item = Arc<dyn SlashCommand>> + '_ {
        self.commands
            .iter()
            .filter(|(name, _)| !self.aliases.contains(*name))
            .map(|(_, cmd)| Arc::clone(cmd))
    }

    /// Return sorted list of command names.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.commands.keys().map(|s| s.as_str()).collect();
        names.sort_unstable();
        names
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
                if let Some(generation) = self.registry.generation() {
                    return menu_items(generation, partial);
                }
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

/// The catalog's menu for `partial` as completion items: the bare path
/// when the command holds it, else the qualified name; an unavailable
/// command says why in its description (SL-SPEC-011 D-17).
fn menu_items(generation: &sven_catalog::Generation, partial: &str) -> Vec<CompletionItem> {
    sven_catalog::menu(generation, partial, &[])
        .into_iter()
        .map(|line| {
            let value = if line.bare {
                line.path.clone()
            } else {
                line.qualified.clone()
            };
            let description = match &line.readiness {
                sven_catalog::Readiness::Unavailable { reason, .. } => {
                    format!("[{}] not here: {reason}", line.namespace)
                }
                _ => format!("[{}] {}", line.namespace, line.description),
            };
            CompletionItem::with_desc(&value, format!("/{value}"), description)
        })
        .collect()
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

        let reg = CommandRegistry::for_remote(Some(project.path()), false);
        let generation = reg.generation().expect("built from the catalog");
        let can_run = |name: &str| {
            generation
                .find(sven_catalog::Kind::Command, name)
                .is_some_and(|e| e.readiness.can_run())
        };
        assert!(can_run("clear") && can_run("compact") && can_run("report"));
        assert!(can_run("goal"), "a goal is steered from anywhere");
        let custom = reg.get("review-pr").expect("the project's own command");
        assert_eq!(custom.description(), "Review a pull request");
        assert!(reg.get("project:review-pr").is_some());
        // The built-in content is there with no file on disk.
        assert!(can_run("sven:review"));
        // Nothing that needs a terminal, nor the model, which the
        // controlling server chooses: listed, greyed, and refused when run.
        for name in ["quit", "abort", "model", "context", "resume", "mode"] {
            assert!(!can_run(name), "{name} runs remotely");
        }
        let refusal = reg.get("mode").unwrap().execute(vec![]);
        assert!(matches!(
            refusal.immediate_action,
            Some(crate::ImmediateAction::Notice { .. })
        ));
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
