// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements trajectory formats that keep what an agent
// decided and what it remembered auditable, for its clients. If your team needs
// expertise in agent audit trails you can procure our services by sending an
// email to info@swedishembedded.com.

//! The records sven files under `extra.sven` on an agent step.
//!
//! ATIF leaves `extra` to its producer. A producer that records something
//! other consumers must be able to rely on files it under a namespace; sven's
//! is `sven`, and this module defines the records a reader can depend on:
//!
//! - `extra.sven.gate` ([`GateRecord`]): what the permission gate decided
//!   about each tool call the step made, who decided it, and any
//!   tool-argument violations a schema pre-check found.
//! - `extra.sven.memory` ([`MemoryRecord`]): what each memory retrieval the
//!   step made returned, and which results were put into the model's context.
//! - `extra.sven.skill` ([`SkillRecord`]): which skill each `skill` load the
//!   step made put into the model's context, and the revision it was.
//! - `extra.sven.timing` ([`TimingRecord`]): how long each tool call the step
//!   made took to run, in wall-clock milliseconds.
//!
//! Three marks sit on an observation result instead of a step:
//! `extra.sven.pinned: true` ([`ObservationEntry::is_pinned`]) says the
//! result was supplied for a continuation instead of coming from running the
//! call; `extra.is_error: true` ([`ObservationEntry::is_error`]) says the
//! tool reported a failure, or the call was answered without running; and
//! `extra.sven.raw_output` ([`ObservationEntry::raw_output`]) keeps the
//! tool's own output where the model was shown something else (truncated,
//! framed as an error). The result's `content` is always what the model was
//! shown ([`CallResult`]).
//!
//! A step can make several calls, so each record is an envelope holding one
//! entry per call, and carries a `schema` string naming its version. A reader
//! refuses a version it does not know instead of guessing at its shape.
//! [`crate::validate_trajectory`] enforces both.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{MessageBody, ObservationEntry};

/// The `extra` key sven's records nest under.
pub const SVEN_EXTRA_KEY: &str = "sven";

/// Files `record` under `extra.sven.<name>`, creating `extra` and the `sven`
/// object when absent and leaving everything else in them as it was.
fn insert_record(extra: &mut Option<Value>, name: &str, record: Value) {
    let extra = extra.get_or_insert_with(|| Value::Object(Map::new()));
    if !extra.is_object() {
        *extra = Value::Object(Map::new());
    }
    let namespace = extra
        .as_object_mut()
        .expect("just ensured object")
        .entry(SVEN_EXTRA_KEY)
        .or_insert_with(|| Value::Object(Map::new()));
    if !namespace.is_object() {
        *namespace = Value::Object(Map::new());
    }
    namespace
        .as_object_mut()
        .expect("just ensured object")
        .insert(name.to_string(), record);
}

// ── extra.sven.gate ──────────────────────────────────────────────────────────

/// What the gate decided about a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateOutcome {
    /// The call was allowed to run.
    Approved,
    /// The call was refused and did not run.
    Denied,
}

/// Who made a gate decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateAuthority {
    /// The session approves every call on its own (an approval mode, or a
    /// rule that pre-approves this call).
    Auto,
    /// A person decided.
    Human,
    /// The party holding the approval gate went away without answering, and
    /// the call was refused for it.
    HandlerDropped,
    /// The permission policy decided with no one asked.
    Policy,
}

/// One way a tool call's arguments broke the tool's parameter schema, as a
/// deterministic JSON Schema check found it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArgumentViolation {
    /// JSON Pointer to the offending value inside the arguments (empty for
    /// the arguments as a whole).
    pub path: String,
    /// The JSON Schema keyword that failed, such as `required` or `type`.
    pub rule: String,
    /// The validator's description of the failure.
    pub message: String,
}

/// The gate's decision about one tool call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateDecision {
    /// Identifies this decision. A decision is made once per call, and the id
    /// is the one the approval request carried, so a record and the request
    /// that produced it can be matched.
    pub decision_id: String,
    /// The `tool_call_id` of the call this decision is about; it names a call
    /// of the same step.
    pub call_id: String,
    /// The capability the call needed (a `ToolCapability` variant name).
    pub capability: String,
    /// The rule that routed the call: `state_allow_set` (the capability is
    /// not permitted in the current state), `requires_approval`, or `allowed`
    /// (the policy let it through unasked).
    pub policy: String,
    /// What was decided.
    #[serde(rename = "decision")]
    pub outcome: GateOutcome,
    /// Who decided it.
    pub decided_by: GateAuthority,
    /// Why, when whoever decided said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// What a schema pre-check of the call's arguments found; empty when the
    /// arguments satisfied the schema.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub violations: Vec<ArgumentViolation>,
}

/// `extra.sven.gate`: the gate decisions of the calls one step made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateRecord {
    /// Always [`GateRecord::SCHEMA`] for a record this crate writes.
    pub schema: String,
    /// One entry per gated call, in call order.
    pub decisions: Vec<GateDecision>,
}

impl GateRecord {
    /// The version string of the shape defined here.
    pub const SCHEMA: &'static str = "sven.gate.v1";
    /// The name this record is filed under inside `extra.sven`.
    pub const NAME: &'static str = "gate";

    /// A record of `decisions`.
    #[must_use]
    pub fn new(decisions: Vec<GateDecision>) -> Self {
        Self {
            schema: Self::SCHEMA.to_string(),
            decisions,
        }
    }

    /// Files this record at `extra.sven.gate`, replacing any earlier one.
    pub fn insert_into_extra(&self, extra: &mut Option<Value>) {
        insert_record(
            extra,
            Self::NAME,
            serde_json::to_value(self).expect("GateRecord always serializes"),
        );
    }

    /// The record at `extra.sven.gate`, if present and well-formed.
    #[must_use]
    pub fn from_extra(extra: &Value) -> Option<Self> {
        let value = extra.get(SVEN_EXTRA_KEY)?.get(Self::NAME)?;
        serde_json::from_value(value.clone()).ok()
    }
}

// ── extra.sven.memory ────────────────────────────────────────────────────────

/// Where in its source a retrieved unit sits, stable across revisions of the
/// source that keep the text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryAnchor {
    /// The headings above the unit, outermost first.
    pub heading_path: Vec<String>,
    /// The unit's position among the blocks under those headings.
    pub block_ordinal: u32,
    /// A digest of the unit's text.
    pub text_fingerprint: String,
}

/// One result of a retrieval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryResult {
    /// The retrieved unit.
    pub unit_id: String,
    /// The revision of the source the unit was cut from.
    pub revision: String,
    /// Where the unit sits in that revision.
    pub anchor: MemoryAnchor,
    /// The retrieval's score for the unit.
    pub score: f64,
    /// The unit's position in the result list, from 1.
    pub rank: u32,
    /// Whether the unit was put into the model's context; a result can be
    /// retrieved and left out.
    pub inserted: bool,
}

/// What one memory retrieval returned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRetrieval {
    /// The `tool_call_id` of the call that retrieved; it names a call of the
    /// same step.
    pub call_id: String,
    /// The query as it was run.
    pub query: String,
    /// The spaces the retrieval searched.
    pub space_ids: Vec<String>,
    /// The index generation the query was answered from.
    pub generation_id: String,
    /// The snapshot of the memory the answer is consistent with, if the store
    /// has snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<String>,
    /// The results, best first.
    pub results: Vec<MemoryResult>,
}

/// `extra.sven.memory`: the retrievals of the calls one step made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    /// Always [`MemoryRecord::SCHEMA`] for a record this crate writes.
    pub schema: String,
    /// One entry per retrieval, in call order.
    pub retrievals: Vec<MemoryRetrieval>,
}

impl MemoryRecord {
    /// The version string of the shape defined here.
    pub const SCHEMA: &'static str = "sven.memory.v1";
    /// The name this record is filed under inside `extra.sven`.
    pub const NAME: &'static str = "memory";

    /// A record of `retrievals`.
    #[must_use]
    pub fn new(retrievals: Vec<MemoryRetrieval>) -> Self {
        Self {
            schema: Self::SCHEMA.to_string(),
            retrievals,
        }
    }

    /// Files this record at `extra.sven.memory`, replacing any earlier one.
    pub fn insert_into_extra(&self, extra: &mut Option<Value>) {
        insert_record(
            extra,
            Self::NAME,
            serde_json::to_value(self).expect("MemoryRecord always serializes"),
        );
    }

    /// The record at `extra.sven.memory`, if present and well-formed.
    #[must_use]
    pub fn from_extra(extra: &Value) -> Option<Self> {
        let value = extra.get(SVEN_EXTRA_KEY)?.get(Self::NAME)?;
        serde_json::from_value(value.clone()).ok()
    }
}

// ── extra.sven.skill ─────────────────────────────────────────────────────────

/// The kind of place a loaded skill was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillOrigin {
    /// Carried in the sven binary.
    Builtin,
    /// A system directory shared by every user of the machine.
    System,
    /// The home directory of the user the session runs as.
    Home,
    /// The project the session works in.
    Project,
    /// A directory above the project or the home directory.
    Ancestor,
    /// Added by the host for the session.
    Served,
    /// Proposed by an agent; recorded for completeness, as a host may load
    /// one in a session of its own to evaluate it.
    Proposed,
    /// A loop package's own skill, held for that run only; its sha is the
    /// bundle's pin of the file.
    Package,
    /// Defined by the conversation agent in its session.
    Session,
    /// An origin a later release records. A reader keeps the record and
    /// does not refuse the trajectory.
    #[serde(other)]
    Other,
}

/// One skill a call loaded into the model's context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillLoad {
    /// The `tool_call_id` of the call that loaded the skill; it names a call
    /// of the same step.
    pub call_id: String,
    /// The skill's command, the path it is loaded by (`engineering/debug`).
    pub command: String,
    /// The version the skill's frontmatter declares, if it declares one. A
    /// declaration, not an identity: two revisions can declare the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The kind of place the skill was found in.
    pub origin: SkillOrigin,
    /// The SHA-256 of the `SKILL.md` bytes that were loaded, as 64 lowercase
    /// hexadecimal digits: the revision the model was given. Bundled files the
    /// skill points at are not part of it; they are read when the model asks.
    pub skill_md_sha256: String,
}

impl SkillLoad {
    /// Whether `digest` is a SHA-256 written as 64 lowercase hex digits.
    #[must_use]
    pub fn is_sha256_hex(digest: &str) -> bool {
        digest.len() == 64
            && digest
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

/// `extra.sven.skill`: the skills the calls of one step loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillRecord {
    /// Always [`SkillRecord::SCHEMA`] for a record this crate writes.
    pub schema: String,
    /// One entry per loaded skill, in call order.
    pub loads: Vec<SkillLoad>,
}

impl SkillRecord {
    /// The version string of the shape defined here.
    pub const SCHEMA: &'static str = "sven.skill.v1";
    /// The name this record is filed under inside `extra.sven`.
    pub const NAME: &'static str = "skill";

    /// A record of `loads`.
    #[must_use]
    pub fn new(loads: Vec<SkillLoad>) -> Self {
        Self {
            schema: Self::SCHEMA.to_string(),
            loads,
        }
    }

    /// Files this record at `extra.sven.skill`, replacing any earlier one.
    pub fn insert_into_extra(&self, extra: &mut Option<Value>) {
        insert_record(
            extra,
            Self::NAME,
            serde_json::to_value(self).expect("SkillRecord always serializes"),
        );
    }

    /// The record at `extra.sven.skill`, if present and well-formed.
    #[must_use]
    pub fn from_extra(extra: &Value) -> Option<Self> {
        let value = extra.get(SVEN_EXTRA_KEY)?.get(Self::NAME)?;
        serde_json::from_value(value.clone()).ok()
    }
}

// ── extra.sven.timing ────────────────────────────────────────────────────────

/// How long one tool call took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CallTiming {
    /// The `tool_call_id` of the call; it names a call of the same step.
    pub call_id: String,
    /// Wall-clock milliseconds from the moment the executor started the tool
    /// to the moment it had an outcome (a result, a failure, the watchdog's
    /// abort). Time spent waiting for approval is not part of it. Finite and
    /// not negative.
    pub duration_ms: f64,
}

/// `extra.sven.timing`: the durations of the calls one step made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimingRecord {
    /// Always [`TimingRecord::SCHEMA`] for a record this crate writes.
    pub schema: String,
    /// One entry per call that ran, in call order. A call that never ran (the
    /// gate refused it, the run was cancelled first) has none.
    pub calls: Vec<CallTiming>,
}

impl TimingRecord {
    /// The version string of the shape defined here.
    pub const SCHEMA: &'static str = "sven.timing.v1";
    /// The name this record is filed under inside `extra.sven`.
    pub const NAME: &'static str = "timing";

    /// A record of `calls`.
    #[must_use]
    pub fn new(calls: Vec<CallTiming>) -> Self {
        Self {
            schema: Self::SCHEMA.to_string(),
            calls,
        }
    }

    /// Files this record at `extra.sven.timing`, replacing any earlier one.
    pub fn insert_into_extra(&self, extra: &mut Option<Value>) {
        insert_record(
            extra,
            Self::NAME,
            serde_json::to_value(self).expect("TimingRecord always serializes"),
        );
    }

    /// The record at `extra.sven.timing`, if present and well-formed.
    #[must_use]
    pub fn from_extra(extra: &Value) -> Option<Self> {
        let value = extra.get(SVEN_EXTRA_KEY)?.get(Self::NAME)?;
        serde_json::from_value(value.clone()).ok()
    }
}

// ── extra.sven.pinned (on an observation result) ─────────────────────────────

impl ObservationEntry {
    /// The name the pinned mark is filed under inside `extra.sven`.
    pub const PINNED: &'static str = "pinned";

    /// Whether this result was supplied for a continuation instead of coming
    /// from running its call: `extra.sven.pinned` is `true`.
    #[must_use]
    pub fn is_pinned(&self) -> bool {
        self.extra
            .as_ref()
            .and_then(|extra| extra.get(SVEN_EXTRA_KEY))
            .and_then(|namespace| namespace.get(Self::PINNED))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Marks this result as supplied (`extra.sven.pinned: true`), or removes
    /// the mark, leaving everything else in `extra` as it was; an `extra`
    /// left empty by the removal is dropped.
    pub fn set_pinned(&mut self, pinned: bool) {
        if pinned {
            insert_record(&mut self.extra, Self::PINNED, Value::Bool(true));
            return;
        }
        self.remove_sven_mark(Self::PINNED);
    }
}

// ── what a call's result was (on an observation result) ─────────────────────

/// What became of one call's result: whether it failed, the text the model
/// was shown in the conversation, and the tool's own output where that
/// differs (a result is truncated to the history's cap and an error is framed
/// as `error: ...` before the model reads it).
///
/// Kept beside the conversation by whoever runs the call, and applied to the
/// call's observation result with [`ObservationEntry::apply_call_result`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallResult {
    /// The `tool_call_id` of the call.
    pub call_id: String,
    /// The tool reported a failure, or the call was answered without running
    /// (the gate refused it, the run stopped first).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_error: bool,
    /// The text the model was shown, when the record the result is applied to
    /// may hold another (a record folded from events that carry the tool's
    /// own output). `None` where the record already holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    /// The tool's own output, when it differs from what the model was shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<String>,
}

impl ObservationEntry {
    /// The key of the error mark inside `extra`.
    pub const IS_ERROR: &'static str = "is_error";
    /// The name the tool's own output is filed under inside `extra.sven`.
    pub const RAW_OUTPUT: &'static str = "raw_output";

    /// Whether the call failed: `extra.is_error` is `true`.
    #[must_use]
    pub fn is_error(&self) -> bool {
        self.extra
            .as_ref()
            .and_then(|extra| extra.get(Self::IS_ERROR))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The tool's own output, when the model was shown something else.
    #[must_use]
    pub fn raw_output(&self) -> Option<&str> {
        self.extra
            .as_ref()?
            .get(SVEN_EXTRA_KEY)?
            .get(Self::RAW_OUTPUT)?
            .as_str()
    }

    /// Makes this result say what `result` knows, replacing what it said
    /// before: its text content becomes what the model was shown, the tool's
    /// own output is kept under `extra.sven.raw_output` only where it differs
    /// from that, and `extra.is_error: true` is there only for a failure.
    ///
    /// When `result.raw` is `None` the text being replaced is taken for the
    /// tool's own output (a record folded from events holds it), and a
    /// result that replaces nothing leaves an earlier `raw_output` as it was.
    /// A result whose content is not plain text (it holds images) keeps its
    /// content. An `extra` left empty is dropped.
    pub fn apply_call_result(&mut self, result: &CallResult) {
        let replaced = match (&result.shown, &mut self.content) {
            (Some(shown), Some(MessageBody::Text(text))) if text != shown => {
                Some(std::mem::replace(text, shown.clone()))
            }
            _ => None,
        };
        let raw = result.raw.clone().or(replaced);
        if let Some(raw) = raw {
            let shown = match &self.content {
                Some(MessageBody::Text(text)) => Some(text.as_str()),
                _ => result.shown.as_deref(),
            };
            if shown == Some(raw.as_str()) {
                self.remove_sven_mark(Self::RAW_OUTPUT);
            } else {
                insert_record(&mut self.extra, Self::RAW_OUTPUT, Value::String(raw));
            }
        }
        let extra = self.extra.get_or_insert_with(|| Value::Object(Map::new()));
        if !extra.is_object() {
            *extra = Value::Object(Map::new());
        }
        let object = extra.as_object_mut().expect("just ensured object");
        if result.is_error {
            object.insert(Self::IS_ERROR.to_string(), Value::Bool(true));
        } else {
            object.remove(Self::IS_ERROR);
        }
        if object.is_empty() {
            self.extra = None;
        }
    }

    /// Removes `extra.sven.<name>`, dropping a `sven` object and an `extra`
    /// left empty.
    fn remove_sven_mark(&mut self, name: &str) {
        let Some(Value::Object(extra)) = self.extra.as_mut() else {
            return;
        };
        if let Some(Value::Object(namespace)) = extra.get_mut(SVEN_EXTRA_KEY) {
            namespace.remove(name);
            if namespace.is_empty() {
                extra.remove(SVEN_EXTRA_KEY);
            }
        }
        if extra.is_empty() {
            self.extra = None;
        }
    }
}
