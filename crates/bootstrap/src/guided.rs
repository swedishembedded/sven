// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting LLM agents to the
// services their users rely on, without taxing every request for its clients.
// If your team needs expertise in agent integrations then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The tools a connected server's guidance tells the model to use.
//!
//! The guidance is in the system prompt from the first request. A deferred
//! session that does not offer the tools it names tells the model to do what
//! it cannot see how to do, so they are loaded at the start, like
//! `tools.preload`, once: a session's first request is fixed, and so is the
//! prefix the provider's prompt cache keeps.

use sven_turn::server_instructions::SharedServerInstructions;

/// The most tools one server's guidance has loaded. A server is not trusted
/// with the size of every request.
const GUIDED_PER_SERVER: usize = 8;

/// A connected server's tool: the server, its own name for the tool, and the
/// name the tool is offered under.
pub(crate) struct Served {
    pub server: String,
    pub name: String,
    pub offered: String,
}

impl From<&sven_mcp_client::McpTool> for Served {
    fn from(tool: &sven_mcp_client::McpTool) -> Self {
        Self {
            server: tool.server_name().to_string(),
            name: tool.original_name().to_string(),
            offered: sven_tool_api::Tool::name(tool).to_string(),
        }
    }
}

/// The tools among `tools` that the guidance of the connected `servers` names,
/// by the names they are offered under, server by server.
pub(crate) fn guided_tools(servers: &SharedServerInstructions, tools: &[Served]) -> Vec<String> {
    let mut names = Vec::new();
    for told in servers.get() {
        // As much of it as anything carries.
        let guidance = servers.of(&told.server).unwrap_or_default();
        let guided = guided(&told.server, &guidance, tools);
        names.extend(guided.into_iter().map(str::to_string));
    }
    names
}

/// The names under which the tools of `server` that its `guidance` names are
/// offered, in the order it first names them, at most [`GUIDED_PER_SERVER`].
/// Only a tool of the server itself counts, by its exact name as a whole word.
fn guided<'a>(server: &str, guidance: &str, tools: &'a [Served]) -> Vec<&'a str> {
    let mut named: Vec<(usize, &str)> = tools
        .iter()
        .filter(|tool| tool.server == server)
        .filter_map(|tool| Some((first_named(guidance, &tool.name)?, tool.offered.as_str())))
        .collect();
    named.sort_unstable();
    named.truncate(GUIDED_PER_SERVER);
    named.into_iter().map(|(_, offered)| offered).collect()
}

/// Where `text` first says `name` as a whole word: not as a part of a longer
/// name.
fn first_named(text: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    text.match_indices(name)
        .map(|(at, _)| at)
        .find(|&at| !goes_on(text[..at].chars().rev()) && !goes_on(text[at + name.len()..].chars()))
}

/// Whether a name goes on into the characters `beside` it. A `.` belongs to a
/// name when more of the name is behind it.
fn goes_on(mut beside: impl Iterator<Item = char>) -> bool {
    let next = match beside.next() {
        Some('.') => beside.next(),
        next => next,
    };
    next.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(server: &str, names: &[&str]) -> Vec<Served> {
        names
            .iter()
            .map(|name| Served {
                server: server.to_string(),
                name: (*name).to_string(),
                offered: format!("{server}-{name}"),
            })
            .collect()
    }

    #[test]
    fn a_tool_is_named_by_its_exact_name_as_a_whole_word_only() {
        let tools = tools("kb", &["find", "find_all", "notes.read", "notes", "drop"]);
        let named = |guidance: &str| guided("kb", guidance, &tools);
        assert_eq!(
            named("Call `find_all`, then find."),
            ["kb-find_all", "kb-find"]
        );
        assert_eq!(named("Read with notes.read."), ["kb-notes.read"]);
        assert!(named("Findings; re-find; finds; kb-drop; Drop; drop_it").is_empty());
        assert_eq!(named("never find_all_of or xfind: (find)"), ["kb-find"]);
    }

    #[test]
    fn a_server_names_only_its_own_tools() {
        let mut both = tools("kb", &["find"]);
        both.extend(tools("mail", &["send"]));
        assert_eq!(guided("kb", "find it, then send it", &both), ["kb-find"]);
    }

    #[test]
    fn a_server_that_names_many_tools_has_the_first_eight_loaded() {
        let names: Vec<String> = (0..20).map(|n| format!("tool_{n:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let guidance = names.iter().rev().copied().collect::<Vec<_>>().join(" ");
        let tools = tools("kb", &names);
        let loaded = guided("kb", &guidance, &tools);
        assert_eq!(loaded.len(), GUIDED_PER_SERVER);
        assert_eq!(loaded[0], "kb-tool_19", "the first it names");
    }
}
