// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! `/report [note]` - mark the conversation for diagnosis: the person's
//! "report this" (SL-SPEC-002 DIA-1). Nothing goes to the model; the surface
//! hands the note to the session (`SessionController::report`), which keeps
//! it in the journal as a `reported` flag.

use crate::{CommandContext, CommandResult, CompletionItem, ImmediateAction, SlashCommand};

pub struct ReportCommand;

impl SlashCommand for ReportCommand {
    fn name(&self) -> &str {
        "report"
    }

    fn description(&self) -> &str {
        "Report a problem with sven in this conversation, with an optional note"
    }

    fn complete(
        &self,
        _arg_index: usize,
        _partial: &str,
        _ctx: &CommandContext,
    ) -> Vec<CompletionItem> {
        vec![]
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        CommandResult {
            immediate_action: Some(ImmediateAction::Report {
                note: args.join(" "),
            }),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_goes_with_the_report_and_nothing_to_the_model() {
        let result = ReportCommand.execute(vec!["the".into(), "recall".into(), "failed".into()]);
        assert!(matches!(
            result.immediate_action,
            Some(ImmediateAction::Report { note }) if note == "the recall failed"
        ));
        assert!(result.message_to_send.is_none());
    }
}
