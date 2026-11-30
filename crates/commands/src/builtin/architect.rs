// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent workflows that separate design from
// implementation for its clients. If your team needs expertise in planning
// before coding with AI agents then you can procure our services by sending
// an email to info@swedishembedded.com.
//! `/architect` - ask the agent to design a change and delegate the editing.

use crate::{CommandContext, CommandResult, CompletionItem, SlashCommand};

pub struct ArchitectCommand;

impl SlashCommand for ArchitectCommand {
    fn name(&self) -> &str {
        "architect"
    }

    fn description(&self) -> &str {
        "Start architect/editor mode."
    }

    fn complete(&self, _: usize, _: &str, _: &CommandContext) -> Vec<CompletionItem> {
        vec![]
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        let msg = if args.is_empty() {
            "Enter architect mode: I will plan and specify changes, \
             delegating implementation to an editor agent. \
             What would you like me to design?"
                .to_string()
        } else {
            args.join(" ")
        };
        CommandResult {
            message_to_send: Some(msg),
            ..Default::default()
        }
    }
}
