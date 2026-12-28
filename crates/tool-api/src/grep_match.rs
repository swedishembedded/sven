// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Searching and reading the lines of a stored output: the [`GrepMatch`]
//! type and the line code both the buffer and context stores use.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::params::opt_u64;
use crate::tool::{ToolCall, ToolOutput};

/// One regex match, optionally associated with a source file.
///
/// Buffer grep results have `file = None` (the handle identifies the source).
/// Context grep results have `file = Some(path)` to identify which file in the
/// directory was matched.
#[derive(Debug, Clone)]
pub struct GrepMatch {
    /// Source file path; `None` for buffer-backed results.
    pub file: Option<PathBuf>,
    pub line_number: usize,
    pub line: String,
    pub context_before: Vec<String>,
    pub context_after: Vec<String>,
}

/// Line `idx` (0-indexed) of `data`, whose lines start at the byte offsets
/// in `line_index`, without its `\n` or `\r\n`; invalid UTF-8 is replaced.
#[must_use]
pub fn line_at(data: &[u8], line_index: &[usize], idx: usize) -> String {
    let start = line_index[idx];
    let end = line_index.get(idx + 1).copied().unwrap_or(data.len());
    let raw = &data[start..end];
    let raw = raw.strip_suffix(b"\n").unwrap_or(raw);
    let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
    String::from_utf8_lossy(raw).into_owned()
}

/// Lines `start_line..=end_line` (1-indexed) of `data` as `L{n}:{text}`,
/// one per line; empty for empty `data`.
///
/// # Errors
/// `start_line` is past the last line.
pub fn read_lines(
    data: &[u8],
    line_index: &[usize],
    start_line: usize,
    end_line: usize,
) -> Result<String, String> {
    if line_index.is_empty() {
        return Ok(String::new());
    }
    let start = start_line.saturating_sub(1);
    if start >= line_index.len() {
        return Err(format!(
            "start_line {} exceeds total lines {}",
            start_line,
            line_index.len()
        ));
    }
    let end = end_line.min(line_index.len());
    Ok((start..end)
        .map(|i| format!("L{}:{}", i + 1, line_at(data, line_index, i)))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Appends to `results` the lines of `data` that `is_match` accepts, each
/// with `context_lines` lines before and after it, until `results` holds
/// `limit` matches. `file` names the source in each match.
pub fn grep_lines(
    is_match: impl Fn(&str) -> bool,
    data: &[u8],
    line_index: &[usize],
    file: Option<&Path>,
    context_lines: usize,
    limit: usize,
    results: &mut Vec<GrepMatch>,
) {
    let total = line_index.len();
    for i in 0..total {
        if results.len() >= limit {
            break;
        }
        let line = line_at(data, line_index, i);
        if !is_match(&line) {
            continue;
        }
        let lines = |range: std::ops::Range<usize>| -> Vec<String> {
            range.map(|j| line_at(data, line_index, j)).collect()
        };
        results.push(GrepMatch {
            file: file.map(Path::to_path_buf),
            line_number: i + 1,
            line,
            context_before: lines(i.saturating_sub(context_lines)..i),
            context_after: lines(i + 1..(i + 1 + context_lines).min(total)),
        });
    }
}

/// What a grep tool answers for `matches` of `pattern`: each match under
/// its file (`unnamed` for a match without one) with its context lines.
#[must_use]
pub fn render_matches(pattern: &str, matches: &[GrepMatch], unnamed: &str) -> String {
    if matches.is_empty() {
        return format!("(no matches for '{pattern}')");
    }
    let mut lines = vec![format!("{} match(es) for '{}':\n", matches.len(), pattern)];
    for m in matches {
        let file = m
            .file
            .as_deref()
            .map_or_else(|| unnamed.to_string(), |p| p.display().to_string());
        let context = |ctx: &String| format!("  {} | {}", m.line_number, ctx);
        lines.extend(m.context_before.iter().map(context));
        lines.push(format!("{}:L{}: {}", file, m.line_number, m.line));
        lines.extend(m.context_after.iter().map(context));
        lines.push(String::new());
    }
    lines.join("\n")
}

/// [`render_matches`] for a search that asked for one match more than the
/// `limit` it shows (`matches` holds at most `limit + 1`): when that extra
/// match is there, it is not shown, and the answer says there are more and
/// gives the call that shows them.
#[must_use]
pub fn render_limited_matches(
    tool: &str,
    handle: &str,
    pattern: &str,
    mut matches: Vec<GrepMatch>,
    limit: usize,
    unnamed: &str,
) -> String {
    let more = matches.len() > limit;
    matches.truncate(limit);
    let mut out = render_matches(pattern, &matches, unnamed);
    if more {
        let plural = if limit == 1 { "match" } else { "matches" };
        out.push_str(&format!(
            "[{limit} {plural} shown, and there are more: call {tool}(handle=\"{handle}\", \
             pattern={pattern:?}, limit={}) to see them, or use a narrower pattern]",
            limit.saturating_mul(2)
        ));
    }
    out
}

/// What a grep tool is asked: which handle, the pattern, and how much to
/// show (2 context lines and 50 matches unless the call says otherwise).
pub struct GrepArgs {
    pub handle: String,
    pub pattern: String,
    pub context_lines: usize,
    pub limit: usize,
}

/// What a line-range read is asked: which handle and lines (1-indexed,
/// inclusive), not yet checked against each other.
pub struct ReadArgs {
    pub handle: String,
    pub start_line: usize,
    pub end_line: usize,
}

impl GrepArgs {
    /// # Errors
    /// The error output for a missing `handle` or `pattern`.
    pub fn from_call(call: &ToolCall) -> Result<Self, ToolOutput> {
        Ok(Self {
            handle: required(call, "handle", Value::as_str)?.to_string(),
            pattern: required(call, "pattern", Value::as_str)?.to_string(),
            context_lines: opt_u64(call, "context_lines").unwrap_or(2) as usize,
            limit: opt_u64(call, "limit").unwrap_or(50) as usize,
        })
    }
}

impl ReadArgs {
    /// # Errors
    /// The error output for a missing `handle`, `start_line` or `end_line`.
    pub fn from_call(call: &ToolCall) -> Result<Self, ToolOutput> {
        Ok(Self {
            handle: required(call, "handle", Value::as_str)?.to_string(),
            start_line: required(call, "start_line", Value::as_u64)? as usize,
            end_line: required(call, "end_line", Value::as_u64)? as usize,
        })
    }
}

fn required<'a, T>(
    call: &'a ToolCall,
    key: &str,
    read: impl Fn(&'a Value) -> Option<T>,
) -> Result<T, ToolOutput> {
    call.args
        .get(key)
        .and_then(read)
        .ok_or_else(|| ToolOutput::err(&call.id, format!("missing required parameter '{key}'")))
}

/// The parameters of a grep tool over handles that `handle` describes, with
/// the tool's own `extra` properties.
#[must_use]
pub fn grep_schema(handle: &str, extra: Value) -> Value {
    schema(
        handle,
        json!({
            "pattern": {
                "type": "string",
                "description": "Regex pattern to search for (Rust regex syntax). \
                                Use (?i) for case-insensitive."
            },
            "context_lines": {
                "type": "integer",
                "description": "Lines of context to show before and after each match (default 2)"
            },
            "limit": {
                "type": "integer",
                "description": "Maximum number of matches to return (default 50)"
            }
        }),
        extra,
        &["handle", "pattern"],
    )
}

/// The parameters of a line-range read over handles that `handle`
/// describes, with the tool's own `extra` properties.
#[must_use]
pub fn read_schema(handle: &str, extra: Value) -> Value {
    schema(
        handle,
        json!({
            "start_line": {
                "type": "integer",
                "description": "First line to read (1-indexed, inclusive)"
            },
            "end_line": {
                "type": "integer",
                "description": "Last line to read (1-indexed, inclusive)"
            }
        }),
        extra,
        &["handle", "start_line", "end_line"],
    )
}

fn schema(handle: &str, shared: Value, extra: Value, required: &[&str]) -> Value {
    let mut properties = json!({ "handle": { "type": "string", "description": handle } });
    for part in [shared, extra] {
        if let (Some(all), Value::Object(part)) = (properties.as_object_mut(), part) {
            all.extend(part);
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}
