// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping agent context small
// without losing evidence for its clients. If your team needs expertise in
// agent context management then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What kind of evidence a tool call's result is, read from the call alone.
//!
//! Context assembly, supersession and reconstruction all classify a call the
//! same way, so the classification has one home below all three.

use std::sync::OnceLock;

use regex::Regex;
use sven_chunks::ChunkKind;

/// Tools whose results are always sent as they are: what they return is
/// what the model works from (a skill's instructions, a tool's definition,
/// its own plan or a person's answer), and an expansion is never demoted.
const NEVER_DEMOTED: &[&str] = &[
    sven_chunks::EXPAND_TOOL_NAME,
    "skill",
    "tools",
    "todo",
    "ask_question",
];

/// What kind of evidence a tool's result is, or `None` when the result has no
/// representation and is always sent as it is. A tool not named here (an MCP
/// server's, a toolkit's) is [`ChunkKind::ToolOutput`]: its results can be as
/// large as any command's, and are demoted the same way.
#[must_use]
pub fn classify(tool: &str, arguments: &str) -> Option<ChunkKind> {
    if NEVER_DEMOTED.contains(&tool) {
        return None;
    }
    match tool {
        "read_file" => Some(ChunkKind::File),
        "shell" => Some(if is_test_command(arguments) {
            ChunkKind::TestResult
        } else {
            ChunkKind::CommandOutput
        }),
        "grep" | "find_file" | "web_fetch" | "web_search" | "read_lints" => {
            Some(ChunkKind::CommandOutput)
        }
        "task" => Some(ChunkKind::SubagentFinding),
        _ => Some(ChunkKind::ToolOutput),
    }
}

fn is_test_command(arguments: &str) -> bool {
    static TEST: OnceLock<Regex> = OnceLock::new();
    let re = TEST.get_or_init(|| {
        Regex::new(r"\b(cargo (test|nextest)|pytest|go test|npm (run )?test|bats|ctest|make (test|check))\b")
            .expect("test command pattern is valid")
    });
    argument(arguments, "command").is_some_and(|c| re.is_match(&c))
}

/// The file a call names in its `path` (or `file_path`) argument.
#[must_use]
pub fn path_argument(arguments: &str) -> Option<String> {
    argument(arguments, "path").or_else(|| argument(arguments, "file_path"))
}

fn argument(arguments: &str, key: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(arguments).ok()?;
    value.get(key)?.as_str().map(str::to_string)
}
