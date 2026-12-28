// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! MCP-prompt-based slash commands.

use std::collections::HashMap;
use std::sync::Arc;

use sven_mcp_client::{McpManager, McpPromptArgInfo, McpPromptInfo};

use crate::{CommandContext, CommandResult, CompletionItem, SlashCommand};

// ── McpPromptCommand ──────────────────────────────────────────────────────────

pub struct McpPromptCommand {
    name: String,
    description: String,
    args: Vec<McpPromptArgInfo>,
    server_name: String,
    prompt_name: String,
    manager: Arc<McpManager>,
}

impl McpPromptCommand {
    pub fn from_info(info: McpPromptInfo, manager: Arc<McpManager>) -> Self {
        Self {
            name: info.slash_path.clone(),
            description: info.description.clone(),
            args: info.arguments.clone(),
            server_name: info.server_name.clone(),
            prompt_name: info.prompt_name.clone(),
            manager,
        }
    }
}

impl SlashCommand for McpPromptCommand {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn complete(
        &self,
        arg_index: usize,
        partial: &str,
        _ctx: &CommandContext,
    ) -> Vec<CompletionItem> {
        if let Some(arg) = self.args.get(arg_index) {
            if partial.is_empty() {
                let display = if arg.required {
                    format!("<{}>", arg.name)
                } else {
                    format!("[{}]", arg.name)
                };
                let hint = format!("or {}=value", arg.name);
                return vec![CompletionItem {
                    value: format!("<{}>", arg.name),
                    display,
                    description: Some(if arg.description.is_empty() {
                        hint
                    } else {
                        format!("{} ({hint})", arg.description)
                    }),
                    score: 0,
                    light: None,
                }];
            }
        }
        vec![]
    }

    fn execute(&self, args: Vec<String>) -> CommandResult {
        let named = bind_arguments(&self.args, &args);

        let result = {
            let mgr = Arc::clone(&self.manager);
            let server = self.server_name.clone();
            let prompt = self.prompt_name.clone();
            tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current()
                    .block_on(async move { mgr.get_prompt(&server, &prompt, named).await })
            })
        };

        match result {
            Ok(text) if !text.is_empty() => CommandResult {
                message_to_send: Some(text),
                ..Default::default()
            },
            Ok(_) => CommandResult::default(),
            Err(e) => CommandResult {
                message_to_send: Some(format!("Error fetching MCP prompt `{}`: {}", self.name, e)),
                ..Default::default()
            },
        }
    }
}

// ── Argument binding ──────────────────────────────────────────────────────────

/// Bind the tokens typed after a slash command to the prompt's arguments.
///
/// Rules, in order:
/// 1. `name=value` and `--name value` tokens whose name is a declared
///    argument bind that argument explicitly (a quoted value may hold spaces).
///    Other tokens, including `a=b` with an unknown name, are free text.
/// 2. The remaining free-text tokens fill the arguments not bound by name.
///    Only *required* arguments take free text: each takes one token, except
///    the last required one, which takes the whole remainder joined by single
///    spaces. When no required argument is left, the first remaining argument
///    takes the remainder instead, so `/prompt find me jobs` works without
///    quotes for a prompt whose arguments are all optional.
///    Further optional arguments are reachable by name only.
fn bind_arguments(defs: &[McpPromptArgInfo], tokens: &[String]) -> HashMap<String, String> {
    let mut bound: HashMap<String, String> = HashMap::new();
    let mut free: Vec<&str> = Vec::new();

    let mut iter = tokens.iter().peekable();
    while let Some(token) = iter.next() {
        let declared = |name: &str| defs.iter().any(|d| d.name == name);
        if let Some((name, value)) = token.split_once('=') {
            if declared(name) {
                bound.insert(name.to_string(), value.to_string());
                continue;
            }
        } else if let Some(name) = token.strip_prefix("--") {
            if declared(name) {
                if let Some(value) = iter.next() {
                    bound.insert(name.to_string(), value.clone());
                    continue;
                }
            }
        }
        free.push(token);
    }

    let open: Vec<&McpPromptArgInfo> = defs
        .iter()
        .filter(|d| !bound.contains_key(&d.name))
        .collect();
    let required: Vec<&&McpPromptArgInfo> = open.iter().filter(|d| d.required).collect();
    let slots: Vec<&McpPromptArgInfo> = if required.is_empty() {
        open.first().copied().into_iter().collect()
    } else {
        required.into_iter().copied().collect()
    };

    let mut free = free.into_iter();
    for (i, def) in slots.iter().enumerate() {
        let value = if i + 1 == slots.len() {
            free.by_ref().collect::<Vec<_>>().join(" ")
        } else {
            free.next().unwrap_or_default().to_string()
        };
        if !value.is_empty() {
            bound.insert(def.name.clone(), value);
        }
    }
    bound
}

// ── Discovery ─────────────────────────────────────────────────────────────────

/// The prompts the servers offer, each with its command, so a caller can
/// make it a catalog candidate (SL-SPEC-011 D-04).
pub async fn discover_mcp_prompt_infos(
    manager: &Arc<McpManager>,
) -> Vec<(McpPromptInfo, McpPromptCommand)> {
    manager
        .prompts()
        .await
        .into_iter()
        .map(|info| {
            let cmd = McpPromptCommand::from_info(info.clone(), Arc::clone(manager));
            (info, cmd)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(name: &str, required: bool) -> McpPromptArgInfo {
        McpPromptArgInfo {
            name: name.into(),
            description: String::new(),
            required,
        }
    }

    fn toks(s: &[&str]) -> Vec<String> {
        s.iter().map(|t| t.to_string()).collect()
    }

    fn all_optional() -> Vec<McpPromptArgInfo> {
        vec![arg("request", false), arg("region", false)]
    }

    #[test]
    fn free_text_fills_the_first_argument_whole() {
        let b = bind_arguments(
            &all_optional(),
            &toks(&["find", "me", "jobs", "near", "Sollentuna"]),
        );
        assert_eq!(b["request"], "find me jobs near Sollentuna");
        assert!(!b.contains_key("region"));
    }

    #[test]
    fn quoted_token_stays_one_value() {
        let b = bind_arguments(&all_optional(), &toks(&["find me jobs"]));
        assert_eq!(b["request"], "find me jobs");
    }

    #[test]
    fn named_arguments_bind_by_equals_and_double_dash() {
        let b = bind_arguments(
            &all_optional(),
            &toks(&["region=Stockholm", "--request", "welder"]),
        );
        assert_eq!(b["region"], "Stockholm");
        assert_eq!(b["request"], "welder");
    }

    #[test]
    fn mixed_free_text_and_named() {
        let b = bind_arguments(&all_optional(), &toks(&["find", "jobs", "region=Solna"]));
        assert_eq!(b["request"], "find jobs");
        assert_eq!(b["region"], "Solna");
    }

    #[test]
    fn unknown_name_stays_free_text() {
        let b = bind_arguments(&all_optional(), &toks(&["a=b", "--nope", "x"]));
        assert_eq!(b["request"], "a=b --nope x");
    }

    #[test]
    fn empty_binds_nothing() {
        assert!(bind_arguments(&all_optional(), &[]).is_empty());
    }

    #[test]
    fn required_arguments_take_one_token_each_last_takes_remainder() {
        let defs = vec![arg("from", true), arg("to", true), arg("note", false)];
        let b = bind_arguments(&defs, &toks(&["a", "b", "c", "d"]));
        assert_eq!(b["from"], "a");
        assert_eq!(b["to"], "b c d");
        assert!(!b.contains_key("note"));
    }

    #[test]
    fn named_required_argument_leaves_remainder_to_the_other() {
        let defs = vec![arg("from", true), arg("to", true)];
        let b = bind_arguments(&defs, &toks(&["to=x", "all", "the", "rest"]));
        assert_eq!(b["to"], "x");
        assert_eq!(b["from"], "all the rest");
    }
}
