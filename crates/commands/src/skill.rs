// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Slash commands loaded from command `.md` files. Agents are not slash
//! commands: the conversation agent starts them (SL-SPEC-011 D-02).

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use sven_workspace::SkillInfo;

use crate::{CommandContext, CommandResult, CompletionItem, SlashCommand};

const MAX_DESCRIPTION_LEN: usize = 100;

fn display_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

fn truncate_to_width_exact(s: &str, max: usize) -> String {
    let mut width = 0;
    let mut end = 0;
    for c in s.chars() {
        let w = UnicodeWidthChar::width(c).unwrap_or(0);
        if width + w > max {
            break;
        }
        width += w;
        end += c.len_utf8();
    }
    s[..end].to_string()
}

fn truncate_description(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    if display_width(trimmed) <= max {
        trimmed.to_string()
    } else {
        format!(
            "{}...",
            truncate_to_width_exact(trimmed, max.saturating_sub(1))
        )
    }
}

// ── SkillCommand ──────────────────────────────────────────────────────────────

/// A slash command backed by a command `.md` file, on disk or held in the
/// binary.
pub struct SkillCommand {
    name: String,
    description: String,
    info: SkillInfo,
    /// What the command's references found (SL-SPEC-011 T-10).
    note: String,
}

impl SkillCommand {
    /// The command `name` (its qualified name) of the file `info`, with the
    /// note of what its references found.
    #[must_use]
    pub fn new(name: String, info: SkillInfo, note: String) -> Self {
        Self {
            name,
            description: truncate_description(&info.description, MAX_DESCRIPTION_LEN),
            info,
            note,
        }
    }
}

impl SlashCommand for SkillCommand {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn complete(&self, _: usize, _: &str, _: &CommandContext) -> Vec<CompletionItem> {
        vec![]
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        // Read again, so an edit since discovery is what runs; the
        // instructions, not the frontmatter.
        let Some(loaded) = self.info.load() else {
            return CommandResult {
                message_to_send: Some(format!(
                    "Error: the command file of /{} cannot be read",
                    self.name
                )),
                ..Default::default()
            };
        };
        let body = format!("{}{}", loaded.body.trim_end(), self.note);
        CommandResult {
            message_to_send: Some(build_content_message(&body, &args)),
            ..Default::default()
        }
    }
}

fn build_content_message(content: &str, args: &[String]) -> String {
    let task = args.join(" ");
    let task = task.trim();
    if task.is_empty() {
        content.trim_end().to_string()
    } else {
        format!("{}\n\nTask: {task}", content.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CommandContext;
    use std::path::PathBuf;
    use sven_mcp_client::McpServers;
    use sven_model_drivers::Providers;

    fn make_cmd(name: &str, description: &str, content: &str) -> (SkillCommand, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cmd.md");
        std::fs::write(&path, content).unwrap();
        let info = SkillInfo {
            command: name.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            version: None,
            skill_md_path: path,
            skill_dir: dir.path().to_path_buf(),
            content: String::new(),
            sven_meta: None,
            origin: sven_workspace::SkillOrigin::Project,
            held: None,
        };
        (
            SkillCommand::new(name.to_string(), info, String::new()),
            dir,
        )
    }

    fn ctx() -> CommandContext<'static> {
        // Statics: a constant-initialised map has no heap to leak.
        static PROVIDERS: std::sync::LazyLock<Providers> = std::sync::LazyLock::new(Providers::new);
        static MCP_SERVERS: std::sync::LazyLock<McpServers> =
            std::sync::LazyLock::new(McpServers::new);
        CommandContext {
            providers: &PROVIDERS,
            mcp_servers: &MCP_SERVERS,
            current_model_provider: String::new(),
            current_model_name: String::new(),
        }
    }

    #[test]
    fn execute_no_args_returns_content() {
        let (cmd, _guard) = make_cmd("sven/plan", "Plan.", "## Instructions\n\nDo things.");
        let result = cmd.execute(vec![]);
        assert_eq!(
            result.message_to_send.as_deref(),
            Some("## Instructions\n\nDo things.")
        );
    }

    #[test]
    fn execute_sends_the_instructions_without_their_frontmatter() {
        let (cmd, _guard) = make_cmd(
            "review",
            "Review.",
            "---\ndescription: Review a pull request\n---\nReview it carefully.\n",
        );
        assert_eq!(
            cmd.execute(vec![]).message_to_send.as_deref(),
            Some("Review it carefully.")
        );
    }

    #[test]
    fn execute_with_task_appends_task() {
        let (cmd, _guard) = make_cmd("sven/plan", "Plan.", "## Instructions\n\nDo things.");
        let result = cmd.execute(vec!["fix the CI".to_string()]);
        let msg = result.message_to_send.unwrap();
        assert!(msg.contains("## Instructions"));
        assert!(msg.contains("Task: fix the CI"));
    }

    #[test]
    fn the_note_of_its_references_follows_the_instructions() {
        let (cmd, _guard) = make_cmd("review", "Review.", "Review it.");
        let cmd = SkillCommand::new("review".into(), cmd.info, "\n\nRefers to x".into());
        let msg = cmd.execute(vec![]).message_to_send.unwrap();
        assert_eq!(msg, "Review it.\n\nRefers to x");
    }

    #[test]
    fn complete_returns_empty() {
        let (cmd, _guard) = make_cmd("test", "Test.", "body");
        assert!(cmd.complete(0, "partial", &ctx()).is_empty());
        let _ = PathBuf::new();
    }
}
