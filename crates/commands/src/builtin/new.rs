// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `/new` command - start a completely new conversation, here or, with
//! `--on`, in a place of the account that every surface shows.

use crate::{CommandContext, CommandResult, CompletionItem, ImmediateAction, SlashCommand};

/// The place name that means this computer.
pub const HERE: &str = "here";

pub struct NewCommand;

impl SlashCommand for NewCommand {
    fn name(&self) -> &str {
        "new"
    }

    fn description(&self) -> &str {
        "Start a completely new conversation; with --on <place>, one every surface shows"
    }

    fn complete(&self, arg_index: usize, partial: &str, _: &CommandContext) -> Vec<CompletionItem> {
        let (value, shown) = match arg_index {
            0 => ("--on", "start it where every surface can show it"),
            1 => (HERE, "this computer, recorded from its first entry"),
            _ => return vec![],
        };
        if !value.starts_with(partial) {
            return vec![];
        }
        vec![CompletionItem::with_desc(value, value, shown)]
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        let action = match args.split_first() {
            None => ImmediateAction::NewConversation,
            Some((flag, rest)) if flag == "--on" => ImmediateAction::NewConversationOn {
                // A place's name has spaces and brackets: the rest is the name.
                place: (!rest.is_empty()).then(|| rest.join(" ")),
            },
            Some(_) => ImmediateAction::Notice {
                text: "/new starts a conversation here; /new --on lists the places, /new --on <place> starts one there (here is this computer).".into(),
            },
        };
        CommandResult {
            immediate_action: Some(action),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(args: &[&str]) -> ImmediateAction {
        NewCommand
            .execute(args.iter().map(|a| (*a).to_string()).collect())
            .immediate_action
            .unwrap()
    }

    #[test]
    fn without_arguments_it_starts_a_conversation_here_as_before() {
        assert!(matches!(action(&[]), ImmediateAction::NewConversation));
    }

    #[test]
    fn on_names_the_place_with_its_whole_name() {
        assert!(matches!(
            action(&["--on"]),
            ImmediateAction::NewConversationOn { place: None }
        ));
        match action(&["--on", "laptop", "(/work)"]) {
            ImmediateAction::NewConversationOn { place } => {
                assert_eq!(place.as_deref(), Some("laptop (/work)"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn anything_else_says_how_it_is_used() {
        assert!(matches!(
            action(&["--nope"]),
            ImmediateAction::Notice { .. }
        ));
    }
}
