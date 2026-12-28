// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms whose terminal, browser and
// editor offer the same commands, for its clients. If your team needs
// expertise in agent user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The command registry built from the catalog (SL-SPEC-011 R-04): built-in
//! commands, command files and MCP prompts become candidates, the catalog
//! resolves them, and one registry serves the terminal, the remote host and
//! ACP. A person selects only commands; agents and loops are started by the
//! conversation agent (D-01 to D-03).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use sven_catalog::{
    search, Candidate, Entry, Facts, Generation, Kind, Move, Needs, Origin, Readiness, References,
};
use sven_mcp_client::McpPromptInfo;
use sven_workspace::{BuiltinContent, Definitions, Roots, SkillInfo};

use crate::skill::SkillCommand;
use crate::{CommandContext, CommandRegistry, CommandResult, CompletionItem, SlashCommand};

pub use crate::registry::REMOTE_BUILTINS;

/// The built-in commands of the binary as catalog candidates. Those of
/// [`REMOTE_BUILTINS`] run remotely; the others need the terminal.
#[must_use]
pub fn builtin_candidates() -> Vec<Candidate> {
    let builtins = CommandRegistry::with_builtins();
    let mut names = builtins.names();
    names.sort_unstable();
    names
        .into_iter()
        .filter_map(|name| builtins.get(name))
        .map(|cmd| Candidate {
            kind: Kind::Command,
            origin: Origin::Builtin,
            path: cmd.name().to_string(),
            namespace: None,
            name: cmd.name().to_string(),
            description: cmd.description().to_string(),
            outcome: None,
            revision: format!("builtin:{}", env!("CARGO_PKG_VERSION")),
            needs: Needs::default(),
            references: References::default(),
            arguments: Vec::new(),
            runs_remotely: REMOTE_BUILTINS.contains(&cmd.name()),
            depth: 0,
            refusals: Vec::new(),
            relevant: false,
        })
        .collect()
}

/// An MCP prompt as a command candidate (D-04): its namespace is its
/// server.
#[must_use]
pub fn prompt_candidate(info: &McpPromptInfo) -> Candidate {
    Candidate {
        kind: Kind::Command,
        origin: Origin::Served,
        path: info.prompt_name.clone(),
        namespace: Some(info.server_name.clone()),
        name: info.prompt_name.clone(),
        description: info.description.clone(),
        outcome: None,
        revision: format!("prompt:{}:{}", info.server_name, info.prompt_name),
        needs: Needs::default(),
        references: References::default(),
        arguments: info
            .arguments
            .iter()
            .map(|a| sven_catalog::Argument {
                name: a.name.clone(),
                kind: sven_catalog::ArgumentKind::Text,
                required: a.required,
                description: (!a.description.is_empty()).then(|| a.description.clone()),
                choices: Vec::new(),
            })
            .collect(),
        runs_remotely: true,
        depth: 0,
        refusals: Vec::new(),
        relevant: false,
    }
}

/// What a command's references found, as a note for the conversation agent
/// (T-10): each referenced skill, agent and loop with its id and what it is
/// for. The agent decides what to load and start.
#[must_use]
pub fn references_note(generation: &Generation, entry: &Entry) -> String {
    let mut lines = Vec::new();
    let groups = [
        (Kind::Skill, &entry.references.skills, "skill"),
        (Kind::Agent, &entry.references.agents, "agent"),
        (Kind::Loop, &entry.references.loops, "loop"),
    ];
    for (kind, refs, word) in groups {
        for reference in refs {
            if let Some(found) = search(generation, kind, reference).first() {
                lines.push(format!(
                    "- {word} `{}` ({}): {}",
                    found.path,
                    found.id,
                    found.description.lines().next().unwrap_or_default()
                ));
            }
        }
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!(
            "\n\nThis command refers to:\n{}\nLoad a skill with the skill tool; start an agent \
             with the task tool.",
            lines.join("\n")
        )
    }
}

/// A command that cannot run here: selecting it says why and what would
/// make it run (D-17).
pub struct UnavailableCommand {
    name: String,
    description: String,
    reason: String,
    hint: Option<String>,
}

impl SlashCommand for UnavailableCommand {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn complete(&self, _: usize, _: &str, _: &CommandContext) -> Vec<CompletionItem> {
        Vec::new()
    }

    fn execute(&self, _: Vec<String>) -> CommandResult {
        let mut text = format!("/{} is not available here: {}.", self.name, self.reason);
        if let Some(hint) = &self.hint {
            text.push_str(&format!(" {hint}."));
        }
        CommandResult {
            immediate_action: Some(crate::ImmediateAction::Notice { text }),
            ..CommandResult::default()
        }
    }
}

/// The sentence a person reads for a move.
#[must_use]
pub fn move_hint(mv: &Move) -> String {
    mv.sentence()
}

impl CommandRegistry {
    /// The registry of `generation`: every command that is not hidden,
    /// under its qualified name (`sven:review`) and, when it holds it, its
    /// bare path (`review`). Built-in commands come from the binary,
    /// command files from `file_commands`, MCP prompts from `prompts` (by
    /// qualified name). A command that cannot run is registered as an
    /// [`UnavailableCommand`].
    #[must_use]
    pub fn from_generation(
        generation: Arc<Generation>,
        file_commands: &[SkillInfo],
        prompts: Vec<(String, Arc<dyn SlashCommand>)>,
    ) -> Self {
        let builtins = Self::with_builtins();
        let prompts: HashMap<String, Arc<dyn SlashCommand>> = prompts.into_iter().collect();
        let mut reg = Self::empty();
        for entry in generation.of_kind(Kind::Command) {
            let command: Arc<dyn SlashCommand> = match &entry.readiness {
                Readiness::Unavailable { reason, r#move } => Arc::new(UnavailableCommand {
                    name: entry.qualified.clone(),
                    description: entry.description.clone(),
                    reason: reason.clone(),
                    hint: r#move.as_ref().map(move_hint),
                }),
                _ => match command_of(entry, &generation, &builtins, file_commands, &prompts) {
                    Some(c) => c,
                    None => continue,
                },
            };
            reg.register_as(&entry.qualified, Arc::clone(&command), false);
            if entry.bare {
                reg.register_as(&entry.path, command, true);
            }
        }
        reg.generation = Some(generation);
        reg
    }

    /// The commands a session driven from elsewhere offers in
    /// `project_root`, with the built-in content and the person's home. A
    /// `hosted` session has the hosted effects only (no shell, no files of
    /// its own); any other has every effect and the programs and variables
    /// found on this computer.
    #[must_use]
    pub fn for_remote(project_root: Option<&Path>, hosted: bool) -> Self {
        static CONTENT: std::sync::OnceLock<BuiltinContent> = std::sync::OnceLock::new();
        let content = CONTENT.get_or_init(|| BuiltinContent::from_static(sven_content::FILES));
        let home = sven_workspace::home_for_discovery();
        let found = sven_workspace::discover_definitions(&Roots {
            project_root,
            home: home.as_deref(),
            include_system: true,
            workspace_children: false,
            builtin: Some(content),
        });
        let mut facts = if hosted {
            Facts {
                effects: sven_catalog::HOSTED_EFFECTS.map(String::from).into(),
                hosted: true,
                signed_in: true,
                ..Facts::default()
            }
        } else {
            found.probe_facts(&sven_catalog::ALL_EFFECTS)
        };
        facts.remote = true;
        let generation = resolve_session(&found, Vec::new(), &facts, 1);
        Self::from_generation(Arc::new(generation), &found.commands, Vec::new())
    }

    /// The generation the registry was built from, when it was.
    #[must_use]
    pub fn generation(&self) -> Option<&Arc<Generation>> {
        self.generation.as_ref()
    }
}

/// The generation of a session: the built-in commands, everything `found`
/// holds and `served` (MCP prompts and served definitions), resolved
/// against `facts`.
#[must_use]
pub fn resolve_session(
    found: &Definitions,
    served: Vec<Candidate>,
    facts: &Facts,
    number: u64,
) -> Generation {
    let mut candidates = builtin_candidates();
    candidates.extend(found.candidates());
    candidates.extend(served);
    sven_catalog::resolve(candidates, facts, number)
}

fn command_of(
    entry: &Entry,
    generation: &Generation,
    builtins: &CommandRegistry,
    file_commands: &[SkillInfo],
    prompts: &HashMap<String, Arc<dyn SlashCommand>>,
) -> Option<Arc<dyn SlashCommand>> {
    if entry.origin == Origin::Served {
        return prompts.get(&entry.qualified).cloned();
    }
    if let Some(file) = file_commands
        .iter()
        .find(|c| c.origin.catalog() == entry.origin && c.command == entry.path)
    {
        return Some(Arc::new(SkillCommand::new(
            entry.qualified.clone(),
            file.clone(),
            references_note(generation, entry),
        )));
    }
    if entry.origin == Origin::Builtin {
        return builtins.get(&entry.path);
    }
    None
}
