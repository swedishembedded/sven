// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! ATIF-trajectory-backed session storage - sven's session persistence
//! format. [`crate::chat_document`]'s YAML `ChatDocument` is read-only legacy
//! input that [`import_legacy_chat_document`] converts when it is opened.
//!
//! Everything here is built on top of the standalone `atif` crate (ATIF
//! v1.7 model, validator, and persistence helpers).
//!
//! # Layout
//!
//! - [`SvenSessionMeta`] - sven-specific session metadata (title, status,
//!   mode, parent link, timestamps) that has no dedicated ATIF field, stored
//!   under `Trajectory.extra.sven`.
//! - [`ChatUsage`]-to-[`atif::FinalMetrics`] mapping helpers.
//! - [`StepAssembler`] - the turn assembler: folds a flat stream of user
//!   messages / assistant text / tool calls / tool results / thinking /
//!   context-compaction events into turn-shaped [`atif::TraceStep`]s, and
//!   the reverse ([`steps_to_messages`]) for reseeding an agent's history.
//! - File I/O built directly on `atif::persist` (new `sessions/` directory,
//!   `.json` extension, deliberately separate from the legacy `chats/`
//!   directory so old and new files never collide in the same listing).
//! - [`import_legacy_chat_document`] - one-way YAML `ChatDocument` → ATIF
//!   `Trajectory` importer for opening a user's pre-existing session.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use atif::{FinalMetrics, TraceStep, Trajectory};
use chrono::{DateTime, Utc};
use sven_model::{FunctionCall, Message, MessageContent, Role};

use crate::chat_document;
use crate::chat_document::TurnRecord;
use crate::chat_document::{ChatDocument, ChatStatus, ChatUsage};
use crate::conversation::ConversationRecord;
pub use crate::session_meta::SvenSessionMeta;

pub use sven_trajectory::{default_agent_profile, AGENT_NAME, ATIF_SCHEMA_VERSION};

// ── Usage ⇄ final_metrics mapping ───────────────────────────────────────────

/// Map a legacy [`ChatUsage`] onto ATIF's native `Trajectory.final_metrics`.
///
/// `total_cache_write_tokens` has no dedicated ATIF field, so it is placed
/// at `final_metrics.extra.total_cache_write_tokens` (the spec explicitly
/// allows `extra` there for exactly this: a producer metric not covered by
/// the core schema). Omitted from `extra` when zero, to match `ChatUsage`'s
/// own `is_empty()` convention of not cluttering output with zero values.
pub fn chat_usage_to_final_metrics(usage: &ChatUsage) -> FinalMetrics {
    let mut metrics = FinalMetrics {
        total_prompt_tokens: Some(usage.total_input_tokens),
        total_completion_tokens: Some(usage.total_output_tokens),
        total_cached_tokens: Some(usage.total_cache_read_tokens),
        total_cost_usd: Some(usage.total_cost_usd),
        ..Default::default()
    };
    if usage.total_cache_write_tokens > 0 {
        metrics.extra = Some(serde_json::json!({
            "total_cache_write_tokens": usage.total_cache_write_tokens,
        }));
    }
    metrics
}

/// Reverse of [`chat_usage_to_final_metrics`]: reconstruct a legacy
/// [`ChatUsage`] from ATIF's native `final_metrics`, reading
/// `total_cache_write_tokens` back out of `extra` if present.
pub fn final_metrics_to_chat_usage(metrics: &FinalMetrics) -> ChatUsage {
    let total_cache_write_tokens = metrics
        .extra
        .as_ref()
        .and_then(|v| v.get("total_cache_write_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    ChatUsage {
        total_input_tokens: metrics.total_prompt_tokens.unwrap_or(0),
        total_output_tokens: metrics.total_completion_tokens.unwrap_or(0),
        total_cache_read_tokens: metrics.total_cached_tokens.unwrap_or(0),
        total_cache_write_tokens,
        total_cost_usd: metrics.total_cost_usd.unwrap_or(0.0),
    }
}

// ── Session identity ─────────────────────────────────────────────────────────

/// Generate a new random session identifier: a v4 UUID string, the same
/// convention `chat_document::SessionId::new()` uses today. ATIF's
/// `Trajectory.session_id` (a plain `Option<String>`) is the canonical home
/// for this - no separate ID newtype is introduced here.
pub fn new_session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub use crate::steps_view::{
    steps_to_conversation_records, steps_to_messages, steps_to_turn_records,
};
pub use sven_trajectory::{messages_to_steps, ContextCompactionDetails, StepAssembler};

/// Batch convenience: assemble a full-fidelity `&[ConversationRecord]`
/// stream (messages, thinking blocks, context-compaction markers) into
/// `Vec<TraceStep>` in one call. Built directly on [`StepAssembler`].
pub fn conversation_records_to_steps(records: &[ConversationRecord]) -> Vec<TraceStep> {
    let mut assembler = StepAssembler::new();
    for record in records {
        push_conversation_record(&mut assembler, record);
    }
    assembler.finish()
}

fn push_conversation_record(assembler: &mut StepAssembler, record: &ConversationRecord) {
    match record {
        ConversationRecord::Message(msg) => assembler.push_message(msg),
        ConversationRecord::Thinking { content } => assembler.push_thinking(content),
        ConversationRecord::ContextCompacted {
            tokens_before,
            tokens_after,
            strategy,
            turn,
        } => assembler.push_context_compacted(
            *tokens_before,
            *tokens_after,
            strategy.as_deref(),
            *turn,
        ),
    }
}

// ── Copied-context preservation on the display→persist path ─────────────────
//
// The display-oriented views ([`steps_to_turn_records`],
// [`steps_to_conversation_records`], [`steps_to_messages`]) all OMIT steps
// with `is_copied_context == Some(true)`. Any caller that rebuilds a
// trajectory's steps from such a display view must therefore carry the
// omitted steps through separately - otherwise opening and re-saving a
// trajectory permanently deletes them (they are real steps; the flag only
// marks them as excluded from SFT export, per [`Trajectory::sft_steps`]).

/// The steps of `trajectory` that display views omit (copied context from a
/// continued trajectory), preserved verbatim for the rebuild path.
pub fn copied_context_steps(trajectory: &Trajectory) -> Vec<TraceStep> {
    trajectory
        .steps
        .iter()
        .filter(|s| s.is_excluded_from_sft())
        .cloned()
        .collect()
}

/// Renumber `copied` contiguously from 1 (spec: step ids are contiguous)
/// and return an assembler that continues after them.
fn seed_copied(copied: &[TraceStep]) -> (Vec<TraceStep>, StepAssembler) {
    let mut out: Vec<TraceStep> = copied.to_vec();
    for (i, step) in out.iter_mut().enumerate() {
        step.step_id = (i + 1) as u64;
    }
    let assembler = StepAssembler::resuming(out.len() as u64 + 1);
    (out, assembler)
}

/// Like [`conversation_records_to_steps`], but prepends `copied` (the steps
/// the display view omitted - see [`copied_context_steps`]) so a
/// display→persist round trip does not delete them. Fresh steps are numbered
/// after the copied prefix, keeping the sequence contiguous from 1.
pub fn conversation_records_to_steps_with_copied_context(
    copied: &[TraceStep],
    records: &[ConversationRecord],
) -> Vec<TraceStep> {
    if copied.is_empty() {
        return conversation_records_to_steps(records);
    }
    let (mut out, mut assembler) = seed_copied(copied);
    for record in records {
        push_conversation_record(&mut assembler, record);
    }
    out.extend(assembler.finish());
    out
}

/// Like [`turn_records_to_steps`], but prepends `copied` - the
/// [`TurnRecord`]-path twin of
/// [`conversation_records_to_steps_with_copied_context`].
pub fn turn_records_to_steps_with_copied_context(
    copied: &[TraceStep],
    turns: &[TurnRecord],
) -> Vec<TraceStep> {
    if copied.is_empty() {
        return turn_records_to_steps(turns);
    }
    let (mut out, mut assembler) = seed_copied(copied);
    for turn in turns {
        push_turn_record(&mut assembler, turn);
    }
    out.extend(assembler.finish());
    out
}

/// Batch convenience: assemble a legacy `&[TurnRecord]` list (from a YAML
/// `ChatDocument`) into `Vec<TraceStep>` in one call. Built directly on
/// [`StepAssembler`]; used by [`import_legacy_chat_document`].
pub fn turn_records_to_steps(turns: &[TurnRecord]) -> Vec<TraceStep> {
    let mut assembler = StepAssembler::new();
    for turn in turns {
        push_turn_record(&mut assembler, turn);
    }
    assembler.finish()
}

fn push_turn_record(assembler: &mut StepAssembler, turn: &TurnRecord) {
    match turn {
        TurnRecord::User { content } => assembler.push_message(&Message::user(content)),
        TurnRecord::Assistant { content } => assembler.push_message(&Message::assistant(content)),
        TurnRecord::Thinking { content } => assembler.push_thinking(content),
        TurnRecord::ToolCall {
            tool_call_id,
            name,
            arguments,
        } => {
            let args_json = crate::chat_document::yaml_to_json_str(arguments);
            assembler.push_message(&Message {
                role: Role::Assistant,
                content: MessageContent::ToolCall {
                    tool_call_id: tool_call_id.clone(),
                    function: FunctionCall {
                        name: name.clone(),
                        arguments: args_json,
                    },
                },
                reasoning: None,
                sampled: None,
            });
        }
        TurnRecord::ToolResult {
            tool_call_id,
            content,
        } => {
            assembler.push_message(&Message::tool_result(tool_call_id.clone(), content));
        }
        TurnRecord::ContextCompacted {
            tokens_before,
            tokens_after,
            strategy,
            turn,
        } => assembler.push_context_compacted(
            *tokens_before,
            *tokens_after,
            strategy.as_deref(),
            *turn,
        ),
    }
}

// ── File I/O built on atif::persist ────────────────────────────────────────

/// Directory sven stores ATIF trajectory session files in.
///
/// Defaults to `$XDG_DATA_HOME/sven/sessions` (i.e. `~/.local/share/sven/sessions`),
/// deliberately a *new* directory, distinct from the legacy
/// `chat_document::chat_dir()` (`.../sven/chats`), so old `.yaml` files and
/// new `.json` trajectory files never collide in the same directory listing.
pub fn session_dir() -> PathBuf {
    sven_roots::data_dir()
        .unwrap_or_else(|| {
            sven_roots::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".local")
                .join("share")
        })
        .join("sven")
        .join("sessions")
}

/// Where the local surfaces (the terminal, headless runs, editor sessions)
/// keep each conversation's journal (`sven-journal`): one directory per
/// conversation under it, named by its session id.
pub fn journal_dir() -> PathBuf {
    session_dir().join("journal")
}

/// Create the session directory if it does not exist and return its path.
pub fn ensure_session_dir() -> Result<PathBuf> {
    let dir = session_dir();
    fs::create_dir_all(&dir)
        .with_context(|| format!("creating session directory {}", dir.display()))?;
    Ok(dir)
}

/// The canonical file path for a session, given its `session_id`.
pub fn session_path(session_id: &str) -> PathBuf {
    session_dir().join(format!("{session_id}.json"))
}

/// Load a trajectory from an explicit file path.
///
/// Callers that want to *write* a session go through
/// [`atif::persist::write_trajectory_atomic`] directly (see the TUI's
/// `save_history_async`).
pub fn load_session_from(path: &Path) -> Result<Trajectory> {
    let (trajectory, _fingerprint) = atif::persist::read_trajectory_with_fingerprint(path)?;
    Ok(trajectory)
}

/// Summary of a session shown when listing sessions, built from a cheap
/// header-only read (never deserializes the `steps` array).
#[derive(Debug, Clone)]
pub struct SessionEntry {
    /// `Trajectory.session_id`, or an empty string if absent (shouldn't
    /// happen for a file this module wrote).
    pub session_id: String,
    /// Full path to the session's `.json` file.
    pub path: PathBuf,
    /// sven's own metadata (title, status, ...), if present and well-formed.
    pub meta: Option<SvenSessionMeta>,
    /// Aggregate token/cost metrics, if present.
    pub final_metrics: Option<FinalMetrics>,
}

/// List all session files in [`session_dir`], most recently updated first
/// (falling back to filename order for entries with no `meta.updated_at`).
/// Uses [`atif::persist::read_trajectory_header`] so listing stays cheap
/// even with a huge `steps` array in any individual file.
pub fn list_sessions(limit: Option<usize>) -> Result<Vec<SessionEntry>> {
    let dir = session_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut entries = Vec::new();
    for entry in fs::read_dir(&dir).context("reading session directory")? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        match atif::persist::read_trajectory_header(&path) {
            Ok(header) => {
                let meta = header
                    .extra
                    .as_ref()
                    .and_then(|extra| extra.get(SvenSessionMeta::EXTRA_KEY))
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                entries.push(SessionEntry {
                    session_id: header.session_id.clone().unwrap_or_default(),
                    path,
                    meta,
                    final_metrics: header.final_metrics,
                });
            }
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "skipping malformed session file");
            }
        }
    }

    entries.sort_by(|a, b| {
        let updated_a = a.meta.as_ref().map(|m| m.updated_at);
        let updated_b = b.meta.as_ref().map(|m| m.updated_at);
        updated_b.cmp(&updated_a)
    });
    if let Some(n) = limit {
        entries.truncate(n);
    }
    Ok(entries)
}

// ── Unified listing: new ATIF sessions + legacy YAML chats ─────────────────

/// One row in the unified session picker: either a native ATIF session
/// (`is_legacy == false`) or a legacy YAML chat that has not yet been
/// re-saved in the new format (`is_legacy == true`).
///
/// # Legacy visibility policy
///
/// A legacy `.yaml` chat is surfaced here **only until** a same-`session_id`
/// `.json` file exists in [`session_dir`] - once a legacy session is opened
/// and saved again (which always writes the new format; see
/// [`import_legacy_chat_document`]'s doc comment), its `.json` twin appears
/// in the new-format listing under the same id and this function stops
/// surfacing the old `.yaml` entry. The original `.yaml` file itself is
/// **never deleted or modified** by this crate - it is left on disk,
/// superseded, purely for manual archival/recovery. This keeps the picker
/// free of duplicate rows while never destroying old data.
#[derive(Debug, Clone)]
pub struct UnifiedSessionEntry {
    /// Session identifier (shared between the legacy and new-format file for
    /// the same session, since [`import_legacy_chat_document`] preserves it).
    pub session_id: String,
    /// Full path to the backing file (`.json` if `!is_legacy`, `.yaml` if `is_legacy`).
    pub path: PathBuf,
    /// Human-readable title.
    pub title: String,
    /// Session lifecycle status.
    pub status: ChatStatus,
    /// Parent session ID when this is a subagent task conversation.
    pub parent_session_id: Option<String>,
    /// Cumulative token usage and cost, if any.
    pub usage: Option<ChatUsage>,
    /// When this session was last updated.
    pub updated_at: DateTime<Utc>,
    /// `true` iff this entry is backed by a legacy YAML `ChatDocument` file
    /// with no new-format `.json` twin yet.
    pub is_legacy: bool,
    /// The directory it worked in, when recorded.
    pub working_directory: Option<String>,
    /// Where it was started, when recorded.
    pub origin: Option<String>,
    /// The person's labels for it.
    pub labels: Vec<String>,
}

/// List every known session - native ATIF sessions from [`session_dir`] plus
/// any legacy YAML chats from [`crate::chat_document::chat_dir`] that have not
/// yet been superseded by a same-id `.json` file - most recently updated
/// first. See [`UnifiedSessionEntry`]'s doc comment for the exact legacy
/// visibility policy.
///
/// Uses [`list_sessions`] (header-only reads) for the new-format half, so
/// listing stays cheap even with many/large session files.
pub fn list_all_sessions(limit: Option<usize>) -> Result<Vec<UnifiedSessionEntry>> {
    let native = list_sessions(None)?;
    let legacy = crate::chat_document::list_chats(None).unwrap_or_default();
    let mut out = merge_native_and_legacy(native, legacy);
    out.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
    if let Some(n) = limit {
        out.truncate(n);
    }
    Ok(out)
}

/// Pure merge/dedup step behind [`list_all_sessions`], factored out so it can
/// be unit-tested without touching the real [`session_dir`]/[`crate::chat_document::chat_dir`]
/// filesystem locations. Does not sort or truncate - callers do that.
fn merge_native_and_legacy(
    native: Vec<SessionEntry>,
    legacy: Vec<crate::chat_document::ChatEntry>,
) -> Vec<UnifiedSessionEntry> {
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<UnifiedSessionEntry> = Vec::with_capacity(native.len() + legacy.len());

    for entry in native {
        seen_ids.insert(entry.session_id.clone());
        let (title, status, parent_session_id, updated_at) = match &entry.meta {
            Some(meta) => (
                meta.title.clone(),
                meta.status,
                meta.parent_session_id.clone(),
                meta.updated_at,
            ),
            None => (
                "Untitled".to_string(),
                ChatStatus::default(),
                None,
                Utc::now(),
            ),
        };
        let usage = entry
            .final_metrics
            .as_ref()
            .map(final_metrics_to_chat_usage);
        out.push(UnifiedSessionEntry {
            session_id: entry.session_id,
            path: entry.path,
            title,
            status,
            parent_session_id,
            usage,
            updated_at,
            is_legacy: false,
            working_directory: entry
                .meta
                .as_ref()
                .and_then(|m| m.working_directory.clone()),
            origin: entry.meta.as_ref().and_then(|m| m.origin.clone()),
            labels: entry
                .meta
                .as_ref()
                .map(|m| m.labels.clone())
                .unwrap_or_default(),
        });
    }

    for chat in legacy {
        let id = chat.id.as_str().to_string();
        if seen_ids.contains(&id) {
            // Superseded by a new-format twin; do not surface the legacy row.
            continue;
        }
        out.push(UnifiedSessionEntry {
            session_id: id,
            path: chat.path,
            title: chat.title,
            status: chat.status,
            parent_session_id: chat.parent_id.map(|p| p.as_str().to_string()),
            usage: chat.usage,
            updated_at: chat.updated_at,
            is_legacy: true,
            working_directory: None,
            origin: None,
            labels: Vec::new(),
        });
    }

    out
}

// ── Legacy YAML importer ────────────────────────────────────────────────────

/// One-way importer: read an existing legacy [`ChatDocument`] (YAML format)
/// and produce an equivalent ATIF [`Trajectory`]. Read-only - there is no
/// writer back to the old format from this module.
///
/// Mapping applied:
/// - `id` → `session_id`.
/// - `model` → `agent.model_name`.
/// - `turns` → `steps`, via [`turn_records_to_steps`] (full-fidelity turn
///   assembly, including thinking and context-compaction turns).
/// - `usage` (when non-empty) → `final_metrics`, via
///   [`chat_usage_to_final_metrics`].
/// - `title`/`status`/`mode`/`parent_id`/`created_at`/`updated_at` →
///   `extra.sven`, via [`SvenSessionMeta`].
pub fn import_legacy_chat_document(doc: &ChatDocument) -> Trajectory {
    let mut agent = default_agent_profile();
    if let Some(model) = &doc.model {
        agent = agent.with_model(model.clone());
    }

    let mut trajectory = Trajectory::new(ATIF_SCHEMA_VERSION, agent);
    trajectory.session_id = Some(doc.id.as_str().to_string());
    trajectory.steps = turn_records_to_steps(&doc.turns);

    if let Some(usage) = &doc.usage {
        if !usage.is_empty() {
            trajectory.final_metrics = Some(chat_usage_to_final_metrics(usage));
        }
    }

    let meta = SvenSessionMeta {
        title: doc.title.clone(),
        status: doc.status,
        mode: doc.mode.clone(),
        parent_session_id: doc.parent_id.as_ref().map(|p| p.as_str().to_string()),
        created_at: doc.created_at,
        updated_at: doc.updated_at,
        working_directory: None,
        origin: None,
        labels: Vec::new(),
    };
    meta.apply_to_trajectory(&mut trajectory);

    trajectory
}

/// Outcome of a [`migrate_legacy_chats`] run: the session id of every chat in
/// each of the three buckets.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MigrationSummary {
    /// Converted and written out this run (or, under `dry_run`, would be).
    pub migrated: Vec<String>,
    /// Already had a `.json` trajectory at the target path - left untouched.
    pub skipped_existing: Vec<String>,
    /// `(session_id, error message)` for chats that failed to read or convert.
    pub failed: Vec<(String, String)>,
}

/// Bulk one-shot migration: every legacy `.yaml` chat in [`chat_document::chat_dir`]
/// that doesn't already have a corresponding ATIF `.json` file in
/// [`session_dir`] is converted via [`import_legacy_chat_document`] and
/// written out.
///
/// Idempotent - an existing `.json` for a session id is left untouched, never
/// overwritten (lazy per-open import already produces exactly one write per
/// session the first time it's opened; this just runs that same conversion
/// up front for every legacy chat at once instead of one at a time). The
/// original `.yaml` file is never modified or deleted.
///
/// `dry_run` reports what would happen (same [`MigrationSummary`] shape)
/// without writing anything or creating [`session_dir`].
pub fn migrate_legacy_chats(dry_run: bool) -> Result<MigrationSummary> {
    migrate_legacy_chats_between(&chat_document::chat_dir(), &session_dir(), dry_run)
}

/// [`migrate_legacy_chats`]'s implementation, parameterized on the source
/// (legacy `.yaml`) and target (ATIF `.json`) directories so it's testable
/// without touching the real `$XDG_DATA_HOME`.
fn migrate_legacy_chats_between(
    chat_dir: &Path,
    session_dir: &Path,
    dry_run: bool,
) -> Result<MigrationSummary> {
    let mut summary = MigrationSummary::default();
    if !chat_dir.exists() {
        return Ok(summary);
    }
    if !dry_run {
        fs::create_dir_all(session_dir)
            .with_context(|| format!("creating session directory {}", session_dir.display()))?;
    }
    for entry in
        fs::read_dir(chat_dir).with_context(|| format!("reading {}", chat_dir.display()))?
    {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("yaml") {
            continue;
        }
        let id = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let target = session_dir.join(format!("{id}.json"));
        if target.exists() {
            summary.skipped_existing.push(id);
            continue;
        }
        if dry_run {
            summary.migrated.push(id);
            continue;
        }
        match chat_document::load_chat_from(&path) {
            Ok(doc) => {
                let trajectory = import_legacy_chat_document(&doc);
                match atif::persist::write_trajectory(&target, &trajectory) {
                    Ok(()) => summary.migrated.push(id),
                    Err(e) => summary.failed.push((id, e.to_string())),
                }
            }
            Err(e) => summary.failed.push((id, e.to_string())),
        }
    }
    summary.migrated.sort();
    summary.skipped_existing.sort();
    summary.failed.sort();
    Ok(summary)
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "trace_session_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "trace_session_meta_tests.rs"]
mod meta_tests;
