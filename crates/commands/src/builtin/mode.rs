// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `/mode` command - switch the agent mode for the next queued message.

use sven_vocab::AgentMode;

use crate::{CommandContext, CommandResult, CompletionItem, ImmediateAction, SlashCommand};

pub struct ModeCommand;

/// How `/mode` is used, for a surface that says so when it is used wrongly.
pub const USAGE: &str = "Use /mode with one of: agent, plan, research.";

/// All supported mode names with their descriptions.
static MODES: &[(&str, &str)] = &[
    (
        "research",
        "Read-only tools - explores and answers, no writes",
    ),
    (
        "plan",
        "Generates a structured plan without making code changes",
    ),
    ("agent", "Full agent with read/write tools (default)"),
];

impl SlashCommand for ModeCommand {
    fn name(&self) -> &str {
        "mode"
    }

    fn description(&self) -> &str {
        "Switch agent mode for the next message (research / plan / agent)"
    }

    fn complete(
        &self,
        arg_index: usize,
        partial: &str,
        _ctx: &CommandContext,
    ) -> Vec<CompletionItem> {
        if arg_index != 0 {
            return vec![];
        }

        let items: Vec<CompletionItem> = MODES
            .iter()
            .map(|(name, desc)| CompletionItem::with_desc(*name, *name, *desc))
            .collect();

        crate::completion::filter_and_rank(items, partial)
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        // Every mode named here is in `USAGE`. `/mode` alone names no word to
        // refuse: it is told how the command is used.
        let Some(mode_str) = args.into_iter().next() else {
            return CommandResult {
                immediate_action: Some(ImmediateAction::Notice {
                    text: USAGE.to_string(),
                }),
                ..Default::default()
            };
        };
        match AgentMode::parse(&mode_str) {
            Ok(mode) => CommandResult {
                mode_override: Some(mode),
                ..Default::default()
            },
            Err(refusal) => CommandResult {
                immediate_action: Some(ImmediateAction::Notice {
                    text: format!("{refusal}\n\n{USAGE}"),
                }),
                ..Default::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execute_research_sets_research_mode() {
        let result = ModeCommand.execute(vec!["research".into()]);
        assert_eq!(result.mode_override, Some(AgentMode::Research));
    }

    #[test]
    fn execute_plan_sets_plan_mode() {
        let result = ModeCommand.execute(vec!["plan".into()]);
        assert_eq!(result.mode_override, Some(AgentMode::Plan));
    }

    #[test]
    fn execute_agent_sets_agent_mode() {
        let result = ModeCommand.execute(vec!["agent".into()]);
        assert_eq!(result.mode_override, Some(AgentMode::Agent));
    }

    #[test]
    fn execute_unknown_mode_returns_no_override() {
        let result = ModeCommand.execute(vec!["invalid".into()]);
        assert!(result.mode_override.is_none());
    }

    /// A word that is not a mode is answered with a notice naming the modes,
    /// not ignored.
    #[test]
    fn a_word_that_is_not_a_mode_is_answered_naming_the_modes() {
        for word in ["chat", "sdlc", "invalid", ""] {
            let result = ModeCommand.execute(vec![word.into()]);
            let Some(ImmediateAction::Notice { text }) = result.immediate_action else {
                panic!("{word:?}: no notice");
            };
            for kept in ["research", "plan", "agent"] {
                assert!(text.contains(kept), "{word:?}: {text}");
            }
        }
    }

    #[test]
    fn execute_empty_args_returns_no_override() {
        let result = ModeCommand.execute(vec![]);
        assert!(result.mode_override.is_none());
    }

    #[test]
    fn execute_does_not_set_model_or_immediate_action() {
        let result = ModeCommand.execute(vec!["plan".into()]);
        assert!(result.model_override.is_none());
        assert!(result.immediate_action.is_none());
        assert!(result.message_to_send.is_none());
    }

    #[test]
    fn complete_returns_all_three_modes_when_filter_is_empty() {
        use crate::CommandContext;
        use sven_mcp_client::McpServers;
        use sven_model_drivers::Providers;
        let ctx = CommandContext {
            providers: &Providers::new(),
            mcp_servers: &McpServers::new(),
            current_model_provider: "openai".into(),
            current_model_name: "gpt-4o".into(),
        };
        let items = ModeCommand.complete(0, "", &ctx);
        let names: Vec<&str> = items.iter().map(|i| i.value.as_str()).collect();
        assert!(names.contains(&"research"));
        assert!(names.contains(&"plan"));
        assert!(names.contains(&"agent"));
    }

    #[test]
    fn complete_filters_by_prefix() {
        use crate::CommandContext;
        use sven_mcp_client::McpServers;
        use sven_model_drivers::Providers;
        let ctx = CommandContext {
            providers: &Providers::new(),
            mcp_servers: &McpServers::new(),
            current_model_provider: "openai".into(),
            current_model_name: "gpt-4o".into(),
        };
        let items = ModeCommand.complete(0, "res", &ctx);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].value, "research");
    }
}
