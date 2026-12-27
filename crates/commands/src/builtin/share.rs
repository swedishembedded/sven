// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping an auditable record of
// agent work done in a terminal for its clients. If your team needs
// expertise in agent records and audit then you can procure our services by
// sending an email to info@swedishembedded.com.
//! `/share` - share the session open in the terminal with the server the
//! person is signed in to, with its full history (SL-SPEC-004 TUI-33): the
//! same upload as `sven share <session>`, for the session the person is in.
//! Nothing goes to the model.

use crate::{CommandContext, CommandResult, CompletionItem, ImmediateAction, SlashCommand};

pub struct ShareCommand;

impl SlashCommand for ShareCommand {
    fn name(&self) -> &str {
        "share"
    }

    fn description(&self) -> &str {
        "Share this session with the server you are signed in to, with its history"
    }

    fn complete(
        &self,
        _arg_index: usize,
        _partial: &str,
        _ctx: &CommandContext,
    ) -> Vec<CompletionItem> {
        vec![]
    }

    fn execute(&self, _args: Vec<String>) -> CommandResult {
        CommandResult {
            immediate_action: Some(ImmediateAction::Share),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_shares_the_session_and_sends_nothing_to_the_model() {
        let result = ShareCommand.execute(vec![]);
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::Share)
        ));
        assert!(result.message_to_send.is_none());
    }
}
