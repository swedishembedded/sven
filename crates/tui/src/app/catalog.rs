// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms whose terminal, browser and
// editor offer the same commands, for its clients. If your team needs
// expertise in agent user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The terminal's commands from the catalog (SL-SPEC-011 TRM-1): one
//! discovery with the built-in content, MCP prompts as commands in the same
//! menu (G-07), and `/refresh` computing a new generation (RES-10).

use std::path::Path;
use std::sync::Arc;

use crate::commands::catalog::{prompt_candidate, resolve_session};
use crate::commands::mcp::McpPromptCommand;
use crate::commands::{CommandRegistry, SlashCommand};

/// The MCP prompts the terminal knows, kept to rebuild the registry.
#[derive(Default)]
pub(crate) struct PromptCommands {
    pub(crate) list: Vec<(sven_catalog::Candidate, Arc<dyn SlashCommand>)>,
}

impl PromptCommands {
    pub(crate) fn set(&mut self, prompts: Vec<(sven_mcp_client::McpPromptInfo, McpPromptCommand)>) {
        self.list = prompts
            .into_iter()
            .map(|(info, cmd)| {
                (
                    prompt_candidate(&info),
                    Arc::new(cmd) as Arc<dyn SlashCommand>,
                )
            })
            .collect();
    }
}

/// The registry and the skills and agents of a terminal session at
/// `project_root`, as generation `number`.
pub(crate) fn build(
    project_root: Option<&Path>,
    prompts: &PromptCommands,
    signed_in: bool,
    number: u64,
) -> (CommandRegistry, sven_workspace::Definitions) {
    let found = sven_bootstrap::catalog::discover(project_root, false);
    let mut facts = found.probe_facts(&sven_catalog::ALL_EFFECTS);
    facts.signed_in = signed_in;
    let served: Vec<sven_catalog::Candidate> =
        prompts.list.iter().map(|(c, _)| c.clone()).collect();
    let generation = resolve_session(&found, served, &facts, number);
    let named: Vec<(String, Arc<dyn SlashCommand>)> = prompts
        .list
        .iter()
        .map(|(c, cmd)| {
            let ns = sven_catalog::namespace_of(c.origin, c.namespace.as_deref());
            (sven_catalog::qualified_name(&ns, &c.path), Arc::clone(cmd))
        })
        .collect();
    let registry = CommandRegistry::from_generation(Arc::new(generation), &found.commands, named);
    (registry, found)
}

impl super::App {
    /// Compute a new generation: rediscover the definitions, refresh the
    /// session's skills and agents, and swap the command registry.
    pub(crate) fn rebuild_commands(&mut self) {
        self.catalog_number += 1;
        let (registry, found) = build(
            self.project_root.as_deref(),
            &self.prompt_commands,
            self.mcp_manager.is_some(),
            self.catalog_number,
        );
        self.shared_skills.set(found.skills);
        self.shared_agents.set(found.agents);
        let registry = Arc::new(registry);
        self.completion_manager = crate::commands::CompletionManager::new(Arc::clone(&registry));
        self.command_registry = registry;
    }
}
