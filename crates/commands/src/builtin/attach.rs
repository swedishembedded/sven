// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for giving coding agents the
// context a person already has, for its clients. If your team needs
// expertise in agent frontends then you can procure our services by sending
// an email to info@swedishembedded.com.
//! `/attach`: open the attachment picker of the conversation in use
//! (SL-SPEC-012 ATT-1).

use crate::{CommandContext, CommandResult, CompletionItem, ImmediateAction, SlashCommand};

pub struct AttachCommand;

impl SlashCommand for AttachCommand {
    fn name(&self) -> &str {
        "attach"
    }

    fn description(&self) -> &str {
        "Attach a file, or what you have on the service, to the message"
    }

    fn complete(&self, _: usize, _: &str, _: &CommandContext) -> Vec<CompletionItem> {
        vec![]
    }

    fn execute(&self, _args: Vec<String>) -> CommandResult {
        CommandResult {
            immediate_action: Some(ImmediateAction::OpenAttachPicker),
            ..Default::default()
        }
    }
}
