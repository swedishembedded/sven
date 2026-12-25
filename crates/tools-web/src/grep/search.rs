// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for code search that behaves the
// same on every machine an agent runs on for its clients. If your team needs
// expertise in tooling for autonomous coding agents then you can procure our
// services by sending an email to info@swedishembedded.com.

//! The `grep` tool's search, in this process, on ripgrep's own libraries.
//!
//! It depends on no program being installed, so it behaves the same on every
//! host: it skips what `.gitignore` and `.ignore` files exclude (in a
//! repository or not) and hidden paths, stops reading a file at its first NUL
//! byte (a binary file is skipped, not scanned), keeps at most `limit` lines
//! of output however many matches there are, and stops between two reads of
//! at most a buffer once [`Stop`] is raised: a call that is dropped leaves no
//! search running.

use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use grep_matcher::Matcher;
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{
    BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkContextKind, SinkMatch,
};
use ignore::overrides::OverrideBuilder;
use ignore::WalkBuilder;

/// What `whole_project` leaves out, beyond what ignore files and hidden
/// paths already do (as gitignore globs).
const PROJECT_EXCLUDES: &[&str] = &[
    ".git/",
    "target/",
    "node_modules/",
    "dist/",
    "__pycache__/",
    "*.lock",
];

/// How matches are reported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// `path:line:column:text` per match, `path-line-text` per context line.
    Content,
    /// One `path` per file with a match.
    FilesWithMatches,
    /// `path:count` of matching lines per file with a match.
    Count,
}

impl Mode {
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        match name {
            "content" => Ok(Self::Content),
            "files_with_matches" => Ok(Self::FilesWithMatches),
            "count" => Ok(Self::Count),
            other => Err(format!(
                "unknown output_mode '{other}': use content, files_with_matches or count"
            )),
        }
    }
}

/// One search.
#[derive(Clone, Debug)]
pub(crate) struct Query {
    pub(crate) pattern: String,
    pub(crate) case_sensitive: bool,
    /// A file-name glob a file must match.
    pub(crate) include: Option<String>,
    /// Also leave out [`PROJECT_EXCLUDES`].
    pub(crate) whole_project: bool,
    pub(crate) mode: Mode,
    /// Lines around each match, [`Mode::Content`] only.
    pub(crate) context_lines: usize,
    /// Output lines kept; the rest are only counted.
    pub(crate) limit: usize,
}

/// What a search found and what it looked at.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Found {
    /// At most `limit` output lines.
    pub(crate) lines: Vec<String>,
    /// Output lines past `limit`, counted but not kept.
    pub(crate) more: usize,
    /// Files read to their end (or to their first match, for
    /// [`Mode::FilesWithMatches`]).
    pub(crate) files_searched: usize,
    /// Files skipped at their first NUL byte.
    pub(crate) binary_skipped: usize,
    /// Files or directories that could not be read.
    pub(crate) unreadable: usize,
    /// How many lines [`Found::lines`] keeps.
    limit: usize,
}

/// Raised to stop a search. [`Stop::on_drop`] raises it when the guard goes,
/// which is how a dropped call ends the search it started.
#[derive(Clone, Debug, Default)]
pub(crate) struct Stop(Arc<AtomicBool>);

impl Stop {
    pub(crate) fn raise(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    fn raised(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// A guard that raises this flag when dropped.
    pub(crate) fn on_drop(&self) -> RaiseOnDrop {
        RaiseOnDrop(self.clone())
    }
}

/// Raises its [`Stop`] when dropped.
pub(crate) struct RaiseOnDrop(Stop);

impl Drop for RaiseOnDrop {
    fn drop(&mut self) {
        self.0.raise();
    }
}

/// Why a search did not finish.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failed {
    /// The pattern, the glob or the path is wrong; the message says how.
    Invalid(String),
    /// [`Stop`] was raised.
    Stopped,
}

/// Searches `path` (a file or a directory, relative paths read from the
/// current directory or `cwd`) for `query`. Paths are reported as the walk
/// reaches them from `path`, without a leading `./`.
pub(crate) fn search(
    cwd: Option<&Path>,
    path: &str,
    query: &Query,
    stop: &Stop,
) -> Result<Found, Failed> {
    let root = match cwd {
        Some(dir) => dir.join(path),
        None => Path::new(path).to_path_buf(),
    };
    if !root.exists() {
        return Err(Failed::Invalid(format!(
            "{path}: no such file or directory"
        )));
    }
    let matcher = RegexMatcherBuilder::new()
        .case_insensitive(!query.case_sensitive)
        .build(&query.pattern)
        .map_err(|e| Failed::Invalid(format!("invalid regular expression: {e}")))?;
    let mut overrides = OverrideBuilder::new(&root);
    if let Some(glob) = &query.include {
        overrides
            .add(glob)
            .map_err(|e| Failed::Invalid(format!("invalid include glob: {e}")))?;
    }
    if query.whole_project {
        for exclude in PROJECT_EXCLUDES {
            overrides
                .add(&format!("!{exclude}"))
                .map_err(|e| Failed::Invalid(format!("exclude {exclude}: {e}")))?;
        }
    }
    let overrides = overrides
        .build()
        .map_err(|e| Failed::Invalid(format!("invalid include glob: {e}")))?;
    let walk = WalkBuilder::new(&root)
        .standard_filters(true)
        // `.gitignore` states what the project does not consider its own,
        // whether or not the tree is a git checkout.
        .require_git(false)
        .overrides(overrides)
        .sort_by_file_name(|a, b| a.cmp(b))
        .build();

    let context = if query.mode == Mode::Content {
        query.context_lines
    } else {
        0
    };
    let mut searcher = SearcherBuilder::new()
        .binary_detection(BinaryDetection::quit(b'\x00'))
        .line_number(true)
        .before_context(context)
        .after_context(context)
        .build();
    let mut found = Found {
        limit: query.limit,
        ..Found::default()
    };
    for entry in walk {
        if stop.raised() {
            return Err(Failed::Stopped);
        }
        let Ok(entry) = entry else {
            found.unreadable += 1;
            continue;
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let shown = display_path(cwd, entry.path());
        let Ok(file) = std::fs::File::open(entry.path()) else {
            found.unreadable += 1;
            continue;
        };
        let mut sink = FileSink::new(&matcher, query.mode, &shown, &mut found);
        let reader = StoppableReader { inner: file, stop };
        match searcher.search_reader(&matcher, reader, &mut sink) {
            Ok(()) => {}
            Err(_) if stop.raised() => return Err(Failed::Stopped),
            Err(_) => {
                sink.found.unreadable += 1;
                continue;
            }
        }
        sink.finish_file();
    }
    if stop.raised() {
        return Err(Failed::Stopped);
    }
    Ok(found)
}

/// `path` as the model names it: relative to `cwd` when under it, `/`
/// separated, no leading `./`.
fn display_path(cwd: Option<&Path>, path: &Path) -> String {
    let relative = cwd
        .and_then(|dir| path.strip_prefix(dir).ok())
        .unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    text.strip_prefix("./").unwrap_or(&text).to_string()
}

/// A file read that fails once [`Stop`] is raised, so a search inside one
/// large file ends within one buffer.
struct StoppableReader<'a> {
    inner: std::fs::File,
    stop: &'a Stop,
}

impl Read for StoppableReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // Not `Interrupted`: readers retry that kind, and the search would
        // spin instead of ending.
        if self.stop.raised() {
            return Err(io::Error::other("search stopped"));
        }
        self.inner.read(buf)
    }
}

/// Collects one file's output into [`Found`].
struct FileSink<'a> {
    matcher: &'a RegexMatcher,
    mode: Mode,
    path: &'a str,
    found: &'a mut Found,
    matching_lines: usize,
    binary: bool,
}

impl<'a> FileSink<'a> {
    fn new(matcher: &'a RegexMatcher, mode: Mode, path: &'a str, found: &'a mut Found) -> Self {
        Self {
            matcher,
            mode,
            path,
            found,
            matching_lines: 0,
            binary: false,
        }
    }

    /// Called once the file was searched without error.
    fn finish_file(&mut self) {
        if self.binary {
            self.found.binary_skipped += 1;
            return;
        }
        self.found.files_searched += 1;
        match self.mode {
            Mode::Count if self.matching_lines > 0 => {
                let line = format!("{}:{}", self.path, self.matching_lines);
                self.found.push(line);
            }
            Mode::FilesWithMatches if self.matching_lines > 0 => {
                let line = self.path.to_string();
                self.found.push(line);
            }
            _ => {}
        }
    }
}

impl Sink for &mut FileSink<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, mat: &SinkMatch<'_>) -> Result<bool, io::Error> {
        self.matching_lines += 1;
        match self.mode {
            Mode::FilesWithMatches => Ok(false),
            Mode::Count => Ok(true),
            Mode::Content => {
                let number = mat.line_number().unwrap_or(0);
                // One output line per match on the line, at its 1-based
                // byte column (a pattern matching only the line's end, such
                // as `$`, at column 1).
                let text = trim_line_end(mat.bytes());
                let mut columns = Vec::new();
                self.matcher
                    .find_iter(text, |m| {
                        columns.push(m.start() + 1);
                        true
                    })
                    .map_err(io::Error::other)?;
                if columns.is_empty() {
                    columns.push(1);
                }
                let text = String::from_utf8_lossy(text);
                for column in columns {
                    let line = format!("{}:{number}:{column}:{text}", self.path);
                    self.found.push(line);
                }
                Ok(true)
            }
        }
    }

    fn context(&mut self, _: &Searcher, context: &SinkContext<'_>) -> Result<bool, io::Error> {
        if matches!(context.kind(), SinkContextKind::Other) {
            return Ok(true);
        }
        let number = context.line_number().unwrap_or(0);
        let text = String::from_utf8_lossy(trim_line_end(context.bytes()));
        let line = format!("{}-{number}-{text}", self.path);
        self.found.push(line);
        Ok(true)
    }

    fn context_break(&mut self, _: &Searcher) -> Result<bool, io::Error> {
        self.found.push("--".to_string());
        Ok(true)
    }

    fn binary_data(&mut self, _: &Searcher, _offset: u64) -> Result<bool, io::Error> {
        self.binary = true;
        Ok(false)
    }
}

impl Found {
    /// Keeps `line` while fewer than `limit` are kept, else counts it.
    fn push(&mut self, line: String) {
        if self.lines.len() < self.limit {
            self.lines.push(line);
        } else {
            self.more += 1;
        }
    }
}

fn trim_line_end(bytes: &[u8]) -> &[u8] {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.strip_suffix(b"\r").unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stopped read fails in a way no reader retries, so a search inside
    /// one large file ends at its next read.
    #[test]
    fn a_stopped_read_fails_without_asking_to_be_retried() {
        let file = tempfile::tempfile().unwrap();
        let stop = Stop::default();
        stop.raise();
        let mut reader = StoppableReader {
            inner: file,
            stop: &stop,
        };
        let error = reader.read(&mut [0; 16]).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::Interrupted);
    }
}
