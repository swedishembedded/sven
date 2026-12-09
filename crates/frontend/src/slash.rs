// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent front-ends that behave the same on
// every surface for its clients. If your team needs expertise in interactive
// agent tooling then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a slash command typed at a session asks of the surface: the one
//! reading of a command's [`CommandResult`], shared by the terminal and the
//! remote host. How each surface carries an action out (a pager, a reply, a
//! request to its kernel session) stays with that surface.

use sven_vocab::AgentMode;

use crate::commands::{invocation, CommandRegistry, CommandResult, ImmediateAction};

/// A line that names a command, and what that command asks for.
#[derive(Debug)]
pub struct Slash {
    /// The command's name, without the slash.
    pub name: String,
    pub action: SlashAction,
}

/// What a command asks of the surface, one thing at a time.
#[derive(Debug)]
pub enum SlashAction {
    /// An effect the surface itself produces (quit, clear, compact, a goal,
    /// a notice, ...). It is the whole of the command: any model, mode or
    /// message the command also named is not acted on.
    Act(ImmediateAction),
    /// The command stands for a message: send `text`, switching to `model`
    /// and `mode` first when it names them.
    Send {
        text: String,
        model: Option<String>,
        mode: Option<AgentMode>,
    },
    /// Use `model` and/or `mode` from the next message on.
    Switch {
        model: Option<String>,
        mode: Option<AgentMode>,
    },
    /// The command does nothing with these arguments (`/model` alone).
    Nothing,
}

impl From<CommandResult> for SlashAction {
    fn from(result: CommandResult) -> Self {
        let CommandResult {
            model_override: model,
            mode_override: mode,
            message_to_send,
            immediate_action,
        } = result;
        match (immediate_action, message_to_send) {
            (Some(action), _) => Self::Act(action),
            (None, Some(text)) => Self::Send { text, model, mode },
            (None, None) if model.is_some() || mode.is_some() => Self::Switch { model, mode },
            (None, None) => Self::Nothing,
        }
    }
}

/// `line` as a command of the first of `registries` that has one by its
/// name; `None` when the line is no slash command or names none of theirs
/// (`/etc/hosts?`). What to do with such a line is the surface's choice.
#[must_use]
pub fn interpret(line: &str, registries: &[&CommandRegistry]) -> Option<Slash> {
    let (name, args) = invocation(line)?;
    let command = registries.iter().find_map(|registry| registry.get(&name))?;
    Some(Slash {
        action: SlashAction::from(command.execute(args)),
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{CompletionItem, SlashCommand};
    use std::sync::Arc;

    /// A command answering with whatever result it was given.
    struct Fixed(&'static str, fn() -> CommandResult);

    impl SlashCommand for Fixed {
        fn name(&self) -> &str {
            self.0
        }
        fn description(&self) -> &str {
            ""
        }
        fn complete(
            &self,
            _: usize,
            _: &str,
            _: &crate::commands::CommandContext,
        ) -> Vec<CompletionItem> {
            vec![]
        }
        fn execute(&self, _: Vec<String>) -> CommandResult {
            (self.1)()
        }
    }

    fn registry(commands: Vec<Fixed>) -> CommandRegistry {
        let mut registry = CommandRegistry::empty();
        for command in commands {
            registry.register(Arc::new(command));
        }
        registry
    }

    /// An action is the whole of a command; a message carries the model and
    /// mode with it; a model or mode alone is a switch.
    #[test]
    fn a_result_means_one_thing_in_a_fixed_order() {
        let everything = || CommandResult {
            model_override: Some("m".into()),
            mode_override: Some(AgentMode::Plan),
            message_to_send: Some("text".into()),
            immediate_action: Some(ImmediateAction::Compact),
        };
        let message = || CommandResult {
            model_override: Some("m".into()),
            message_to_send: Some("text".into()),
            ..CommandResult::default()
        };
        let mode = || CommandResult {
            mode_override: Some(AgentMode::Plan),
            ..CommandResult::default()
        };
        let registry = registry(vec![
            Fixed("all", everything),
            Fixed("message", message),
            Fixed("mode", mode),
            Fixed("none", CommandResult::default),
        ]);
        let action = |line| interpret(line, &[&registry]).expect(line).action;
        assert!(matches!(
            action("/all"),
            SlashAction::Act(ImmediateAction::Compact)
        ));
        assert!(matches!(
            action("/message x"),
            SlashAction::Send { text, model: Some(model), mode: None } if text == "text" && model == "m"
        ));
        assert!(matches!(
            action("/mode"),
            SlashAction::Switch {
                model: None,
                mode: Some(AgentMode::Plan)
            }
        ));
        assert!(matches!(action("/none"), SlashAction::Nothing));
    }

    /// The first registry holding the name answers; a line naming none, or
    /// not a command at all, is left to the surface.
    #[test]
    fn the_first_registry_with_the_name_answers() {
        let first = registry(vec![Fixed("x", CommandResult::default)]);
        let second = registry(vec![
            Fixed("x", || CommandResult {
                immediate_action: Some(ImmediateAction::Quit),
                ..CommandResult::default()
            }),
            Fixed("y", || CommandResult {
                immediate_action: Some(ImmediateAction::Quit),
                ..CommandResult::default()
            }),
        ]);
        let both = [&first, &second];
        assert!(matches!(
            interpret("/x", &both).map(|s| s.action),
            Some(SlashAction::Nothing)
        ));
        let y = interpret("/y now", &both).expect("y");
        assert_eq!(y.name, "y");
        assert!(matches!(y.action, SlashAction::Act(ImmediateAction::Quit)));
        assert!(interpret("/etc/hosts?", &both).is_none());
        assert!(interpret("hello", &both).is_none());
    }
}
