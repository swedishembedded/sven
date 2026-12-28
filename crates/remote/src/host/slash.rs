// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Slash commands typed at a session this host runs for a server.
//!
//! The same catalog the terminal uses ([`CommandRegistry::for_remote`]):
//! a command that needs the terminal is refused with its reason, a command
//! file becomes the message it stands for, and anything
//! else that only looks like a command (`/etc/hosts?`) is an ordinary message.

use std::path::Path;

use sven_catalog::Generation;
use sven_control::catalog::{CatalogPage, Invocation, InvokeOutcome, CATALOG_PAGE_SIZE};
use sven_control::SlashCommandInfo;
use sven_frontend::commands::{CommandRegistry, ImmediateAction};
use sven_frontend::slash::{Slash, SlashAction};
use sven_vocab::goal::GoalCommand;

use super::SessionContext;

/// What a line typed at a session means to this host.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Typed {
    /// An ordinary message, sent as it is.
    Message(String),
    /// A command that stands for a message: send this instead. A command
    /// never sets a model or a mode; the conversation agent starts the
    /// subagents it names (SL-SPEC-011 D-02, D-08).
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

pub(super) fn interpret(text: &str, project_root: &Path, hosted: bool) -> Typed {
    let registry = CommandRegistry::for_remote(Some(project_root), hosted);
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

/// The commands a session here can run, by name, for a server that reads
/// names and descriptions only (SL-SPEC-011 PRO-1): the bare path of a
/// command that holds it, else its qualified name. A command that cannot
/// run here is not in this list.
pub(super) fn available(project_root: &Path, hosted: bool) -> Vec<SlashCommandInfo> {
    let registry = CommandRegistry::for_remote(Some(project_root), hosted);
    let Some(generation) = registry.generation() else {
        return Vec::new();
    };
    let mut commands: Vec<SlashCommandInfo> = generation
        .of_kind(sven_catalog::Kind::Command)
        .filter(|e| e.readiness.can_run())
        .map(|e| SlashCommandInfo {
            name: if e.bare {
                e.path.clone()
            } else {
                e.qualified.clone()
            },
            description: e.description.clone(),
        })
        .collect();
    commands.sort_by(|a, b| a.name.cmp(&b.name));
    commands
}

/// The number and digest of the catalog a host last computed.
#[derive(Debug, Default)]
pub(super) struct CatalogState(std::sync::Mutex<(u64, String)>);

/// The catalog of a session of `context`, with its generation numbered by
/// the host: the number grows when the catalog's entries change. The second
/// value is the new number when it grew.
fn numbered(
    state: &CatalogState,
    project_root: &Path,
    hosted: bool,
) -> (CommandRegistry, Generation, Option<u64>) {
    use sha2::{Digest, Sha256};
    let registry = CommandRegistry::for_remote(Some(project_root), hosted);
    let mut generation = registry
        .generation()
        .map(|g| (**g).clone())
        .unwrap_or_default();
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&generation.entries).unwrap_or_default())
    );
    let mut state = state
        .0
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let changed = if state.1 == digest {
        None
    } else {
        state.0 += 1;
        state.1 = digest;
        Some(state.0)
    };
    generation.number = state.0;
    (registry, generation, changed)
}

/// A page of the catalog of a session here for `query` from `cursor`
/// (`<generation>:<offset>`; a cursor of another generation starts over),
/// and the new generation number when the catalog changed.
pub(super) fn catalog_page(
    context: &SessionContext,
    request_id: Option<String>,
    query: &str,
    cursor: Option<&str>,
) -> (CatalogPage, Option<u64>) {
    page_of(
        &context.catalog,
        (&context.working_dir, context.hosted),
        request_id,
        query,
        cursor,
    )
}

fn page_of(
    state: &CatalogState,
    (project_root, hosted): (&Path, bool),
    request_id: Option<String>,
    query: &str,
    cursor: Option<&str>,
) -> (CatalogPage, Option<u64>) {
    let (_, generation, changed) = numbered(state, project_root, hosted);
    let lines = sven_catalog::menu(&generation, query, &[]);
    let shown = sven_catalog::page(&lines, generation.number, query, cursor, CATALOG_PAGE_SIZE);
    let page = CatalogPage {
        request_id,
        generation: generation.number,
        commands: shown.lines.to_vec(),
        next_cursor: shown.next_cursor,
        complete: shown.complete,
    };
    (page, changed)
}

/// The command line an [`Invocation`] stands for, once the gate admits it
/// (SL-SPEC-011 INV-1, GAT-1): the command's qualified name, its arguments
/// and the input's text. Refused with the outcome to report otherwise.
pub(super) fn invocation_line(
    invocation: &Invocation,
    text: &str,
    project_root: &Path,
    hosted: bool,
) -> Result<String, InvokeOutcome> {
    let registry = CommandRegistry::for_remote(Some(project_root), hosted);
    let generation = registry
        .generation()
        .ok_or_else(|| InvokeOutcome::Refused {
            reason: "this host has no catalog".to_string(),
        })?;
    // The host's generation numbers are its own; a selection made against
    // an older list is checked by its revision instead.
    let entry = sven_catalog::admit(
        generation,
        sven_catalog::Kind::Command,
        &invocation.entry_id,
        invocation.revision.as_deref(),
        None,
        sven_catalog::Requester::Person,
    )
    .map_err(|refusal| InvokeOutcome::of_refusal(&refusal))?;
    if let Some(missing) = entry
        .arguments
        .iter()
        .find(|a| a.required && !invocation.arguments.contains_key(&a.name))
    {
        return Err(InvokeOutcome::NeedsInput {
            argument: missing.name.clone(),
        });
    }
    let mut line = format!("/{}", entry.qualified);
    if entry.origin == sven_catalog::Origin::Served {
        for (name, value) in &invocation.arguments {
            line.push_str(&format!(" {name}={value}"));
        }
        if !text.trim().is_empty() {
            line.push(' ');
            line.push_str(text.trim());
        }
    } else {
        let mut task = text.trim().to_string();
        for (name, value) in &invocation.arguments {
            task.push_str(&format!("\n{name}: {value}"));
        }
        if !task.trim().is_empty() {
            line.push(' ');
            line.push_str(task.trim());
        }
    }
    Ok(line)
}

/// What a person reads for an outcome that is not `Accepted`.
pub(super) fn outcome_text(outcome: &InvokeOutcome) -> String {
    match outcome {
        InvokeOutcome::Accepted => "Started.".to_string(),
        InvokeOutcome::NeedsInput { argument } => {
            format!("The command needs a value for {argument}.")
        }
        InvokeOutcome::Stale { .. } => {
            "The command changed since you selected it; select it again.".to_string()
        }
        InvokeOutcome::Unavailable { reason, r#move } => match r#move {
            Some(mv) => format!(
                "Not available here: {reason}. {}.",
                sven_frontend::commands::catalog::move_hint(mv)
            ),
            None => format!("Not available here: {reason}."),
        },
        InvokeOutcome::Refused { reason } => format!("Not started: {reason}."),
    }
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
            interpret("/review-pr 42", project.path(), false),
            Typed::Expanded("Review the pull request carefully.\n\nTask: 42".to_string())
        );
    }

    #[test]
    fn clear_and_compact_are_commands_the_host_runs_itself() {
        let project = project_with_command();
        assert_eq!(interpret("/clear", project.path(), false), Typed::Clear);
        assert_eq!(interpret("/compact", project.path(), false), Typed::Compact);
        assert_eq!(
            interpret("/report the recall failed", project.path(), false),
            Typed::Report("the recall failed".into())
        );
    }

    #[test]
    fn goal_commands_are_run_by_the_host_never_sent_as_messages() {
        let project = project_with_command();
        assert_eq!(
            interpret("/goal make the tests pass", project.path(), false),
            Typed::Goal(GoalCommand::Set {
                objective: "make the tests pass".into(),
                max_turns: None,
                check: None,
            })
        );
        assert_eq!(
            interpret("/goal --turns unlimited keep going", project.path(), false),
            Typed::Goal(GoalCommand::Set {
                objective: "keep going".into(),
                max_turns: Some(TurnBudget::Unlimited),
                check: None,
            })
        );
        assert_eq!(
            interpret("/goal pause", project.path(), false),
            Typed::Goal(GoalCommand::Pause)
        );
        assert_eq!(interpret("/goal", project.path(), false), Typed::ShowGoal);
        assert!(matches!(
            interpret("/goal check", project.path(), false),
            Typed::Usage(_)
        ));
        assert!(available(project.path(), false)
            .iter()
            .any(|c| c.name == "goal"));
    }

    /// What the host does with `line`, in words.
    fn outcome(line: &str, project_root: &Path) -> String {
        match interpret(line, project_root, false) {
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
    /// with it. A command that needs the terminal is refused with its
    /// reason (SL-SPEC-011 D-17); an agent's name is not a command (D-02).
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
            ("/auditor now", r#"send "/auditor now""#),
            (
                "/review-pr 42",
                r#"send "Review the pull request carefully.\n\nTask: 42""#,
            ),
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
        // No mode or model is chosen in a conversation, and nothing that needs
        // the terminal runs here: each is refused with its reason.
        for line in ["/quit", "/model gpt-4o", "/new", "/mode plan"] {
            let out = outcome(line, project.path());
            assert!(out.contains("not available here"), "{line}: {out}");
        }
    }

    #[test]
    fn a_line_that_only_looks_like_a_command_is_a_message() {
        let project = project_with_command();
        for line in ["hello", "/etc/hosts is empty?"] {
            assert_eq!(
                interpret(line, project.path(), false),
                Typed::Message(line.to_string())
            );
        }
    }

    #[test]
    fn compact_is_offered_with_a_one_line_description() {
        let project = project_with_command();
        let compact = available(project.path(), false)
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
        let names: Vec<String> = available(project.path(), false)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert!(names.contains(&"review-pr".to_string()));
        assert!(!names.contains(&"mode".to_string()));
        assert!(names.contains(&"compact".to_string()));
        assert!(!names.contains(&"quit".to_string()));
    }

    /// SL-SPEC-011 section 14.1: a page of the catalog names each command
    /// with its namespace and readiness; the generation grows only when the
    /// catalog changes; a cursor of another generation starts over.
    #[test]
    fn the_catalog_is_paged_and_numbered_by_its_changes() {
        let project = project_with_command();
        let state = CatalogState::default();
        let (page, changed) = page_of(&state, (project.path(), false), None, "", None);
        assert_eq!(changed, Some(1));
        assert!(page.complete);
        let review = page
            .commands
            .iter()
            .find(|c| c.qualified == "project:review-pr")
            .expect("the project's command");
        assert!(review.readiness.can_run());
        let quit = page.commands.iter().find(|c| c.path == "quit").unwrap();
        assert!(!quit.readiness.can_run(), "listed greyed, with its reason");

        let (again, changed) = page_of(&state, (project.path(), false), None, "review-pr", None);
        assert_eq!(changed, None, "nothing changed");
        assert_eq!(again.generation, 1);
        assert_eq!(again.commands[0].path, "review-pr");

        std::fs::write(
            project.path().join(".sven/commands/extra.md"),
            "---\ndescription: Extra\n---\nX",
        )
        .unwrap();
        let (_, changed) = page_of(&state, (project.path(), false), None, "", Some("1:5"));
        assert_eq!(changed, Some(2));
    }

    /// SL-SPEC-011 INV-1: an invocation runs the command it names with the
    /// input's text, and is refused with its outcome when it cannot.
    #[test]
    fn an_invocation_becomes_its_command_line_or_its_refusal() {
        let project = project_with_command();
        let invocation = |entry_id: &str, revision: Option<&str>| Invocation {
            entry_id: entry_id.to_string(),
            revision: revision.map(String::from),
            generation: None,
            arguments: std::collections::BTreeMap::new(),
        };
        let line = invocation_line(
            &invocation("command:project:review-pr", None),
            "42",
            project.path(),
            false,
        )
        .unwrap();
        assert_eq!(line, "/project:review-pr 42");
        assert_eq!(
            interpret(&line, project.path(), false),
            interpret("/review-pr 42", project.path(), false)
        );

        let stale = invocation_line(
            &invocation("command:project:review-pr", Some("old")),
            "",
            project.path(),
            false,
        );
        assert!(matches!(stale, Err(InvokeOutcome::Stale { .. })));
        let hosted_quit = invocation_line(
            &invocation("command:builtin:quit", None),
            "",
            project.path(),
            true,
        );
        assert!(matches!(
            hosted_quit,
            Err(InvokeOutcome::Unavailable { .. })
        ));
        let missing = invocation_line(
            &invocation("command:project:nothing", None),
            "",
            project.path(),
            false,
        );
        assert!(matches!(missing, Err(InvokeOutcome::Refused { .. })));
    }
}
