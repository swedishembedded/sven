// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Runtime context for an agent session.
//!
//! This is separate from the agent settings (`sven_bootstrap::AgentConfig`),
//! which hold only config-file fields.  [`AgentRuntimeContext`] carries values detected or
//! specified at runtime (project root, git/CI context, prompt overrides,
//! discovered skills).

use std::path::PathBuf;

use sven_model::Message;
use sven_tool_api::PathScope;
use sven_vocab::AgentMode;
use sven_workspace::{SharedAgents, SharedKnowledge, SharedSkills};

use crate::prompts::{compose_override, compose_system_prompt, ComposedPrompt, PromptContext};

/// Environment-detected context injected into an agent at construction time.
#[derive(Debug, Default, Clone)]
pub struct AgentRuntimeContext {
    /// Absolute path to the project root (found via `.git` walk-up).
    pub project_root: Option<PathBuf>,
    /// Pre-formatted git context block (branch, commit, dirty status).
    pub git_context_note: Option<String>,
    /// Pre-formatted CI environment context block.
    pub ci_context_note: Option<String>,
    /// Path of the project context file (`.sven/context.md`, `AGENTS.md`, ...),
    /// when one exists. The system prompt references this path rather than
    /// inlining the file's content on every turn (see [`crate::prompts`]) -
    /// an agent that decides the file is relevant reads it itself with its
    /// normal file tool.
    pub project_context_file: Option<PathBuf>,
    /// Text appended to the default system prompt (from `--append-system-prompt`).
    pub append_system_prompt: Option<String>,
    /// Full system prompt override (from `--system-prompt-file`).
    /// When set, replaces `AgentConfig::system_prompt` entirely.
    pub system_prompt_override: Option<String>,
    /// Suppress Sven's built-in identity/guidelines/project-context prompt
    /// (from `--no-system`). See [`Self::build_system_message`] for exact
    /// semantics when combined with `system_prompt_override`/`append_system_prompt`.
    pub no_system: bool,
    /// With `no_system`, still say what the connected MCP servers say about
    /// using them: a host that keeps its own surroundings out of the prompt
    /// connects servers whose tools the model has to know of.
    pub keep_server_guidance: bool,
    /// Suppress tool availability entirely (from `--no-tools`): no tool
    /// schemas are sent to the model and any tool call is refused. Consumed
    /// by `RuntimeBuilder` (wires `TurnExecutor`/`ToolExecutor`), not by
    /// `build_system_message` - independent of `no_system`.
    pub no_tools: bool,
    /// Skills discovered from the standard search hierarchy.
    ///
    /// Held as [`SharedSkills`] so the TUI can trigger a live refresh (via
    /// `/refresh`) and the next agent turn automatically picks up new skills
    /// when rebuilding the system prompt.
    pub skills: SharedSkills,
    /// Subagents discovered from the standard search hierarchy.
    ///
    /// Held as [`SharedAgents`] so the TUI can trigger a live refresh and the
    /// next agent turn picks up new subagents when rebuilding the system prompt.
    pub agents: SharedAgents,
    /// Knowledge documents discovered from `.sven/knowledge/`.
    ///
    /// Held as [`SharedKnowledge`] for live-refresh parity with skills and
    /// agents.  The `list_knowledge` and `search_knowledge` tools hold a clone
    /// of this and serve reads without touching the filesystem on every call.
    pub knowledge: SharedKnowledge,
    /// What the connected MCP servers say about using them, refreshed as
    /// servers connect; the next system prompt carries it.
    pub server_instructions: crate::server_instructions::SharedServerInstructions,
    /// Pre-formatted knowledge drift warning block, computed once at session
    /// start.  Injected into the system prompt so the agent is immediately
    /// aware of subsystems whose documentation may be stale.
    pub knowledge_drift_note: Option<String>,
    /// How much of each skill, subagent and knowledge entry the system prompt
    /// lists.
    pub disclosure: crate::instructions::InstructionDisclosure,
    /// Prior conversation messages to pre-load into the session history.
    ///
    /// Used when resuming a stored conversation: the tail of the local
    /// conversation store is loaded and injected here so the agent has
    /// context from previous turns.
    pub prior_messages: Vec<Message>,
    /// The directory the session's built-in file tools resolve paths against
    /// and are confined to, and the shell's default working directory.
    /// Unconfined by default: paths resolve against the process working
    /// directory. Independent of `project_root`, which drives discovery and
    /// the prompt but confines nothing.
    pub path_scope: PathScope,
    /// The session's own directory for temporary files: the shell's
    /// `TMPDIR`, named in the prompt. `None` leaves both alone.
    pub scratch_dir: Option<std::path::PathBuf>,
    /// Where a tool publishes a file it wrote as a file of the conversation,
    /// in a session of a service that keeps them (`sven rc`); `None`
    /// elsewhere.
    pub conversation_files: Option<sven_tool_api::files::ConversationFiles>,
    /// The OCR model the person prefers, as their service names it with each
    /// message; `None` outside such a session.
    pub preferred_ocr_model: Option<sven_tool_api::preference::PreferredModel>,
    /// The tools a person named in their messages, which the session's tool
    /// list offers in full without a search (`sven rc`); `None` elsewhere.
    pub mentioned_tools: Option<sven_tool_api::mentions::MentionedTools>,
    /// The session's background commands, held by whoever owns the session
    /// so a rebuild of its tools leaves them running; `None` gives each
    /// tool registry a table of its own.
    #[cfg(not(target_arch = "wasm32"))]
    pub background_jobs: Option<std::sync::Arc<sven_tool_api::jobs::JobTable>>,
    /// The slots every session of the host shares for its sub-agents, when
    /// the host keeps a limit on them (`sven rc`,
    /// [`sven_tool_api::subagent_slots`]); `None`: no limit beyond the
    /// session's own policy.
    pub subagent_slots: Option<std::sync::Arc<sven_tool_api::subagent_slots::SubagentSlots>>,
    /// The session's trace: the surface opens each turn on it, and the
    /// `task` tool starts its sub-agents under the turn's trace.
    pub trace: crate::trace::TurnTrace,
    /// The document processing budget every session of the host shares,
    /// when the host keeps one (`sven rc`,
    /// [`sven_tool_api::document_budget`]); `None`: no limit.
    pub document_budget: Option<std::sync::Arc<sven_tool_api::document_budget::DocumentBudget>>,
    /// Ids of system-prompt sections left out of every system prompt this
    /// context builds (`append`, `knowledge`, ...): a session forked without
    /// a named context block. See `docs/guides/request-replay.md`.
    pub dropped_sections: Vec<String>,
}

impl AgentRuntimeContext {
    /// Build the system message to seed a fresh session's conversation thread,
    /// honouring `no_system`, `system_prompt_override`, and `append_system_prompt`.
    ///
    /// - Default (`no_system` unset): the full built-in identity/guidelines
    ///   prompt (or `system_prompt_override` in its place), plus project/git/CI
    ///   context, skills, agents, and knowledge - exactly what
    ///   [`crate::prompts::system_prompt`] produces.
    /// - `no_system` with neither override nor append text: `None` - no system
    ///   message at all, so zero tokens are spent before the first message.
    /// - `no_system` with `system_prompt_override` set: the override text
    ///   verbatim (plus `append_system_prompt` if also given), with none of
    ///   Sven's built-in identity/guidelines/context sections, but for the
    ///   connected servers' guidance under `keep_server_guidance`.
    /// - `no_system` with only `append_system_prompt` set (no override): the
    ///   appended text alone becomes the entire system message.
    #[must_use]
    pub fn build_system_message(&self, mode: AgentMode) -> Option<Message> {
        self.build_system_prompt(mode)
            .map(|composed| Message::system(composed.text))
    }

    /// [`Self::build_system_message`] with the named sections the text is
    /// made of, for a caller that keeps them beside the message it seeds.
    ///
    /// Sections named in [`Self::dropped_sections`] are left out; a prompt
    /// left with none is no system message at all.
    #[must_use]
    pub fn build_system_prompt(&self, mode: AgentMode) -> Option<ComposedPrompt> {
        let composed = self.compose_system_prompt(mode)?;
        if self.dropped_sections.is_empty() {
            return Some(composed);
        }
        // A prompt without the servers' section tells none of them, and none
        // is told late either.
        if self.dropped_sections.iter().any(|s| s == "mcp_servers") {
            self.server_instructions.not_told_in_prompt();
        }
        Some(composed.without(&self.dropped_sections)).filter(|kept| !kept.text.is_empty())
    }

    fn compose_system_prompt(&self, mode: AgentMode) -> Option<ComposedPrompt> {
        let servers = self.server_instructions.get();
        if self.no_system {
            let told: &[_] = if self.keep_server_guidance {
                self.server_instructions
                    .told_in_prompt(&servers, self.disclosure.servers);
                &servers
            } else {
                self.server_instructions.not_told_in_prompt();
                &[]
            };
            return compose_override(
                self.system_prompt_override.as_deref(),
                crate::server_instructions::section(told, self.disclosure.servers),
                self.append_system_prompt.as_deref(),
            );
        }
        self.server_instructions
            .told_in_prompt(&servers, self.disclosure.servers);
        let ctx = PromptContext {
            project_root: self.project_root.as_deref(),
            scratch_dir: self.scratch_dir.as_deref(),
            git_context: self.git_context_note.as_deref(),
            project_context_file: self.project_context_file.as_deref(),
            ci_context: self.ci_context_note.as_deref(),
            append: self.append_system_prompt.as_deref(),
            skills: self.skills.get(),
            agents: self.agents.get(),
            knowledge: self.knowledge.get(),
            knowledge_drift_note: self.knowledge_drift_note.as_deref(),
            server_instructions: &servers,
            disclosure: self.disclosure,
        };
        Some(compose_system_prompt(
            mode,
            self.system_prompt_override.as_deref(),
            ctx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_context_builds_the_full_default_prompt() {
        let ctx = AgentRuntimeContext::default();
        let msg = ctx
            .build_system_message(AgentMode::Agent)
            .expect("default prompt");
        let text = msg.as_text().unwrap();
        assert!(text.contains("You are Sven"));
        assert!(text.contains("## Guidelines"));
    }

    #[test]
    fn no_system_alone_produces_no_message() {
        let ctx = AgentRuntimeContext {
            no_system: true,
            ..Default::default()
        };
        assert!(ctx.build_system_message(AgentMode::Agent).is_none());
    }

    #[test]
    fn no_system_with_override_uses_override_verbatim() {
        let ctx = AgentRuntimeContext {
            no_system: true,
            system_prompt_override: Some("You are a test bot.".to_string()),
            ..Default::default()
        };
        let msg = ctx
            .build_system_message(AgentMode::Agent)
            .expect("override prompt");
        let text = msg.as_text().unwrap();
        assert_eq!(text, "You are a test bot.");
        assert!(!text.contains("You are Sven"));
    }

    #[test]
    fn no_system_with_override_and_append_combines_both() {
        let ctx = AgentRuntimeContext {
            no_system: true,
            system_prompt_override: Some("Base.".to_string()),
            append_system_prompt: Some("Extra.".to_string()),
            ..Default::default()
        };
        let msg = ctx
            .build_system_message(AgentMode::Agent)
            .expect("combined prompt");
        assert_eq!(msg.as_text().unwrap(), "Base.\n\nExtra.");
    }

    /// A host's own prompt leaves sven's out and still tells the model what
    /// the servers it connected are for, or nobody would use them.
    #[test]
    fn no_system_can_keep_what_the_connected_servers_say() {
        use crate::server_instructions::ServerInstructions;
        let ctx = AgentRuntimeContext {
            no_system: true,
            keep_server_guidance: true,
            system_prompt_override: Some("Base.".to_string()),
            append_system_prompt: Some("Extra.".to_string()),
            ..Default::default()
        };
        let text = || {
            let message = ctx.build_system_message(AgentMode::Agent).unwrap();
            message.as_text().unwrap().to_string()
        };
        assert_eq!(text(), "Base.\n\nExtra.", "no server said anything");
        ctx.server_instructions.set(vec![ServerInstructions {
            server: "notes".into(),
            text: "Keeps the person's notes.".into(),
        }]);
        let told = text();
        assert!(told.starts_with("Base.\n\n## Connected MCP servers"));
        assert!(told.contains("- **notes**: Keeps the person's notes."));
        assert!(told.ends_with("\n\nExtra."));
        assert!(!told.contains("## Guidelines"));
    }

    #[test]
    fn no_system_with_only_append_uses_append_alone() {
        let ctx = AgentRuntimeContext {
            no_system: true,
            append_system_prompt: Some("Just this.".to_string()),
            ..Default::default()
        };
        let msg = ctx
            .build_system_message(AgentMode::Agent)
            .expect("append-only prompt");
        assert_eq!(msg.as_text().unwrap(), "Just this.");
    }

    #[test]
    fn override_without_no_system_still_replaces_default() {
        let ctx = AgentRuntimeContext {
            system_prompt_override: Some("Custom only.".to_string()),
            ..Default::default()
        };
        let msg = ctx
            .build_system_message(AgentMode::Agent)
            .expect("override prompt");
        assert_eq!(msg.as_text().unwrap(), "Custom only.");
    }
}
