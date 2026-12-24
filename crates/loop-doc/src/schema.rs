// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The names of the shared types and the fixed choices of the encoding.
//! `docs/internals/loop-document.md` describes them for a JavaScript
//! implementation; a change here is a change of the format.

/// The format, written to `meta.format`.
pub const FORMAT: &str = "sven-loop-doc/1";

/// Top-level keys of the main document other than `workflow`.
pub(crate) const DOCUMENT: &str = "document";
/// Every task, by name, wherever it is written.
pub(crate) const TASKS: &str = "tasks";
/// The names of the top-level tasks, in order.
pub(crate) const WORKFLOW: &str = "workflow";
/// The imported workflows, by path, as text.
pub(crate) const IMPORTS: &str = "imports";
/// The skills and scripts the bundle carries, by path.
pub(crate) const RESOURCES: &str = "resources";
/// `format` and the document's comment `header`.
pub(crate) const META: &str = "meta";
pub(crate) const META_FORMAT: &str = "format";
pub(crate) const META_HEADER: &str = "header";
/// A task's keys that the encoding holds elsewhere: its name is its key in
/// `tasks`, and a loop's `do:` body is an array of names.
pub(crate) const TASK_NAME: &str = "name";
pub(crate) const TASK_BODY: &str = "do";

/// Keys whose string values are prose: held as `Y.Text`, so concurrent
/// edits of one instruction merge character by character. Every other
/// string is a plain value, replaced whole, because merging two edits of a
/// name or a profile character by character makes a third name nobody
/// wrote. A key here whose value is not a string is encoded as any other.
pub const TEXT_KEYS: &[&str] = &[
    "description",
    "goal",
    "instructions",
    "prompt",
    "run",
    "script",
    "system",
    "task",
    "text",
];

pub(crate) fn is_text_key(key: &str) -> bool {
    TEXT_KEYS.contains(&key)
}

/// The order top-level keys are written in; others follow by name. A
/// replicated map has no order of its own, so every replica writes keys in
/// one fixed order and the text is a function of the document alone.
pub(crate) const TOP_LEVEL_ORDER: &[&str] = &[
    "api_version",
    "name",
    "description",
    "inputs",
    "imports",
    "variables",
    "agent",
    "execution",
    "gates",
    "workflow",
    "success",
    "outputs",
];

/// Where a top-level key is written: its place in [`TOP_LEVEL_ORDER`], or
/// after all of them.
pub(crate) fn top_level_rank(key: &str) -> usize {
    TOP_LEVEL_ORDER
        .iter()
        .position(|k| *k == key)
        .unwrap_or(TOP_LEVEL_ORDER.len())
}
