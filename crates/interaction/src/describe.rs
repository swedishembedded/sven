// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent interfaces that say in plain words what
// an agent is doing for its clients. If your team needs expertise in showing
// tool use to people then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A tool call in words, the same in every surface.
//!
//! Every word comes from what the model already wrote: the few words of
//! intent it gave the call (`sven_vocab::intent`, the call's label), the
//! tool's own one-line summary of its arguments
//! (`sven_tool_api::tool_smart_summary`, the same the terminal shows; a
//! command shows itself), and its name made readable.

use serde_json::Value;

use crate::snapshot::ToolDescription;

/// A tool name as words: `read_file` is "Read file", an MCP tool's
/// `github__create_issue` is "Github: create issue".
fn readable(name: &str) -> String {
    let words = name.replace("__", ": ").replace(['_', '-'], " ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The call of tool `name` with `args`, in words.
#[must_use]
pub fn describe(name: &str, args: &Value) -> ToolDescription {
    let category = sven_tool_api::tool_category(name).to_string();
    // A command shows itself: what runs is what a reader wants to see.
    let command = (category == "shell")
        .then(|| {
            ["shell_command", "command"]
                .iter()
                .find_map(|key| args.get(*key).and_then(Value::as_str))
                .map(|command| command.lines().next().unwrap_or_default().to_string())
        })
        .flatten();
    let summary = command.unwrap_or_else(|| sven_tool_api::tool_smart_summary(name, args));
    let action = readable(name);
    ToolDescription {
        title: if summary.is_empty() {
            action.clone()
        } else {
            summary
        },
        action,
        category,
        intent: sven_vocab::intent::intent_of(args),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_command_is_shown_as_it_runs_never_as_the_models_paraphrase() {
        let described = describe(
            "shell",
            &json!({"description": "List files", "shell_command": "ls -la\necho done"}),
        );
        assert_eq!(described.title, "ls -la");
        assert_eq!(described.category, "shell");
    }

    /// Spec: the intent the model gave a call is its label; the call itself
    /// (a command, as it runs) stays its title.
    #[test]
    fn a_call_carries_the_intent_the_model_gave_it() {
        let described = describe(
            "shell",
            &json!({"intent": " List the\nfiles ", "shell_command": "ls -la"}),
        );
        assert_eq!(described.intent.as_deref(), Some("List the files"));
        assert_eq!(described.title, "ls -la");
        assert_eq!(
            describe("shell", &json!({"shell_command": "ls"})).intent,
            None
        );
    }

    #[test]
    fn a_known_tool_says_what_it_touched() {
        let described = describe("read_file", &json!({"path": "/work/project/src/main.rs"}));
        assert_eq!(described.action, "Read file");
        assert!(described.title.ends_with("main.rs"), "{}", described.title);
    }

    #[test]
    fn a_tool_sven_does_not_know_still_reads_as_words() {
        let described = describe(
            "github__create_issue",
            &json!({"repository": 7, "title": "Fix the build"}),
        );
        assert_eq!(described.action, "Github: create issue");
        assert_eq!(described.title, "Fix the build");

        let bare = describe("refresh_cache", &json!({}));
        assert_eq!(bare.title, "Refresh cache");
    }
}
