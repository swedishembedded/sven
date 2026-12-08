// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Searching and reading the lines of a stored output: the [`GrepMatch`]
//! type and the line code both the buffer and context stores use.

use std::path::{Path, PathBuf};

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
