// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Slash commands typed at a session this host runs for a server.
//!
//! The same registry the terminal uses, cut to what works remotely
//! ([`CommandRegistry::for_remote`]): a project's own command becomes the
//! message it stands for, and anything
//! else that only looks like a command (`/etc/hosts?`) is an ordinary message.

use std::path::Path;

use sven_control::SlashCommandInfo;
use sven_frontend::commands::{CommandRegistry, ImmediateAction};
use sven_frontend::slash::{Slash, SlashAction};
use sven_vocab::goal::GoalCommand;

/// What a line typed at a session means to this host.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    /// An ordinary message, sent as it is.
    Message(String),
    /// A command that stands for a message: send this instead. A model the
    /// command names (a subagent's) is not switched to here.
    Expanded(String),
    /// `/clear`: the session starts over with no conversation.
    Clear,
    /// `/compact`: the session summarises its conversation now.
    Compact,
    /// `/goal ...`: a command for the session's standing goal.
    Goal(GoalCommand),
    /// `/goal` alone: say how the goal stands.
    ShowGoal,
    /// `/report [note]`: mark the conversation for diagnosis.
    Report(String),
    /// A command used wrongly, or one that does not run here: say this back,
    /// send nothing.
    Usage(String),
}

pub(super) fn interpret(text: &str, project_root: &Path) -> Typed {
    let registry = CommandRegistry::for_remote(Some(project_root));
    let Some(Slash { name, action }) = sven_frontend::slash::interpret(text, &[&registry]) else {
        return Typed::Message(text.to_string());
    };
    match action {
        SlashAction::Send { text, .. } => Typed::Expanded(text),
        SlashAction::Act(ImmediateAction::ClearChat | ImmediateAction::NewConversation) => {
            Typed::Clear
        }
        SlashAction::Act(ImmediateAction::Compact) => Typed::Compact,
        SlashAction::Act(ImmediateAction::Goal(command)) => Typed::Goal(command),
        SlashAction::Act(ImmediateAction::ShowGoal) => Typed::ShowGoal,
        SlashAction::Act(ImmediateAction::Report { note }) => Typed::Report(note),
        SlashAction::Act(ImmediateAction::Notice { text }) => Typed::Usage(text),
        _ => Typed::Usage(format!("/{name} cannot be run here.")),
    }
}

/// Keeps the person's `/report` in the conversation's journal
/// (`SessionController::report`), and starts its diagnosis at once when no
/// turn runs (`working`); says what became of it.
pub(super) async fn report(
    controller: Option<&sven_frontend::SessionController>,
    note: String,
    working: bool,
) -> String {
    let Some(controller) = controller else {
        return "Not reported: the conversation has not started yet.".to_string();
    };
    match controller.report(note).await {
        Ok(()) => {
            if !working {
                controller.diagnose_now();
            }
            "Reported: it is kept with the conversation for diagnosis.".to_string()
        }
        Err(e) => format!("Not reported: {e}"),
    }
}

/// The commands a session here offers, by name.
pub(super) fn available(project_root: &Path) -> Vec<SlashCommandInfo> {
    let registry = CommandRegistry::for_remote(Some(project_root));
    let mut commands: Vec<SlashCommandInfo> = registry
        .iter()
        .map(|command| SlashCommandInfo {
            name: command.name().to_string(),
            description: command.description().to_string(),
        })
        .collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_vocab::goal::TurnBudget;

    fn project_with_command() -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        let commands = project.path().join(".sven/commands");
        std::fs::create_dir_all(&commands).unwrap();
        std::fs::write(
            commands.join("review-pr.md"),
            "---\ndescription: Review a pull request\n---\nReview the pull request carefully.\n",
        )
        .unwrap();
        project
    }

    #[test]
    fn a_projects_own_command_stands_for_its_text_and_takes_the_rest_as_the_task() {
        let project = project_with_command();
        assert_eq!(
            interpret("/review-pr 42", project.path()),
            Typed::Expanded("Review the pull request carefully.\n\nTask: 42".to_string())
        );
    }

    #[test]
    fn clear_and_compact_are_commands_the_host_runs_itself() {
        let project = project_with_command();
        assert_eq!(interpret("/clear", project.path()), Typed::Clear);
        assert_eq!(interpret("/compact", project.path()), Typed::Compact);
        assert_eq!(
            interpret("/report the recall failed", project.path()),
            Typed::Report("the recall failed".into())
        );
    }

    #[test]
    fn goal_commands_are_run_by_the_host_never_sent_as_messages() {
        let project = project_with_command();
        assert_eq!(
            interpret("/goal make the tests pass", project.path()),
            Typed::Goal(GoalCommand::Set {
                objective: "make the tests pass".into(),
                max_turns: None,
                check: None,
            })
        );
        assert_eq!(
            interpret("/goal --turns unlimited keep going", project.path()),
            Typed::Goal(GoalCommand::Set {
                objective: "keep going".into(),
                max_turns: Some(TurnBudget::Unlimited),
                check: None,
            })
        );
        assert_eq!(
            interpret("/goal pause", project.path()),
            Typed::Goal(GoalCommand::Pause)
        );
        assert_eq!(interpret("/goal", project.path()), Typed::ShowGoal);
        assert!(matches!(
            interpret("/goal check", project.path()),
            Typed::Usage(_)
        ));
        assert!(available(project.path()).iter().any(|c| c.name == "goal"));
    }

    /// What the host does with `line`, in words.
    fn outcome(line: &str, project_root: &Path) -> String {
        match interpret(line, project_root) {
            Typed::Message(text) => format!("send {text:?}"),
            Typed::Expanded(text) => format!("send {text:?}"),
            Typed::Clear => "clear".to_string(),
            Typed::Compact => "compact".to_string(),
            Typed::Goal(command) => format!("goal {command:?}"),
            Typed::ShowGoal => "show goal".to_string(),
            Typed::Report(note) => format!("report {note:?}"),
            Typed::Usage(text) => format!("reply {text:?}"),
        }
    }

    /// Every kind of line a remote session reads, and what the host does
    /// with it. A subagent's own model is not switched to remotely: its
    /// text is sent on the session's model.
    #[test]
    fn what_the_host_does_with_each_kind_of_line() {
        let project = project_with_command();
        let agents = project.path().join(".sven/agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("auditor.md"),
            "---\ndescription: Audits\nmodel: fast\n---\nAudit the code.\n",
        )
        .unwrap();
        let golden = [
            ("hello", r#"send "hello""#),
            ("/etc/hosts?", r#"send "/etc/hosts?""#),
            ("/quit", r#"send "/quit""#),
            ("/model gpt-4o", r#"send "/model gpt-4o""#),
            ("/new", r#"send "/new""#),
            (
                "/review-pr 42",
                r#"send "Review the pull request carefully.\n\nTask: 42""#,
            ),
            ("/auditor now", r#"send "Audit the code.\n\nTask: now""#),
            // No mode is chosen in a conversation: the line is a message.
            ("/mode plan", r#"send "/mode plan""#),
            ("/clear", "clear"),
            ("/compact", "compact"),
            (
                "/goal ship it",
                r#"goal Set { objective: "ship it", max_turns: None, check: None }"#,
            ),
            ("/goal pause", "goal Pause"),
            ("/goal", "show goal"),
        ];
        for (line, expected) in golden {
            assert_eq!(outcome(line, project.path()), expected, "{line}");
        }
        assert!(outcome("/goal check", project.path()).starts_with("reply "));
    }

    #[test]
    fn a_line_that_only_looks_like_a_command_is_a_message() {
        let project = project_with_command();
        for line in ["hello", "/etc/hosts is empty?", "/quit"] {
            assert_eq!(
                interpret(line, project.path()),
                Typed::Message(line.to_string())
            );
        }
    }

    #[test]
    fn compact_is_offered_with_a_one_line_description() {
        let project = project_with_command();
        let compact = available(project.path())
            .into_iter()
            .find(|c| c.name == "compact")
            .expect("compact is listed");
        assert_eq!(
            compact.description,
            "Summarise the conversation so far to free context"
        );
    }

    #[test]
    fn lists_what_a_session_here_can_run() {
        let project = project_with_command();
        let names: Vec<String> = available(project.path())
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert!(names.contains(&"review-pr".to_string()));
        assert!(!names.contains(&"mode".to_string()));
        assert!(names.contains(&"compact".to_string()));
        assert!(!names.contains(&"quit".to_string()));
    }
}
