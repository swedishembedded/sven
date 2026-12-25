// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! sven's own session metadata, stored under a trajectory's `extra.sven`.

use atif::Trajectory;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::chat_document::ChatStatus;

// ── Session metadata: extra.sven ────────────────────────────────────────────

/// sven-specific session metadata with no dedicated slot in the ATIF core
/// schema, namespaced under `Trajectory.extra.sven` (a nested JSON object)
/// so a generic ATIF consumer can tell sven's bespoke fields apart from
/// anything else stashed in `extra`.
///
/// Fields that *do* have a native ATIF home are NOT duplicated here - see
/// the module docs: `model` lives on `Trajectory.agent.model_name`, and
/// usage/cost live on `Trajectory.final_metrics` (via
/// [`crate::chat_usage_to_final_metrics`] / [`crate::final_metrics_to_chat_usage`]).
///
/// # Parent/child asymmetry
///
/// `parent_session_id` here is a convenience back-reference on a *child*
/// trajectory, kept for O(1) "what's my parent" lookups without scanning
/// every session file on disk - this is the field the TUI reads to link a
/// child session to its parent. It intentionally duplicates
/// information that could, in principle, be derived by scanning every
/// parent's `subagent_trajectories`/observation refs for one that points
/// back at this session.
///
/// ATIF's own native mechanism for this relationship points the *other*
/// way: a parent references its children via `subagent_trajectories` +
/// `SubagentTrajectoryRef`, designed for single-file embedding (see
/// [`crate::StepAssembler::push_subagent_embedded`], used by the CI runner today).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SvenSessionMeta {
    /// Human-readable title, generated from first user message or model API.
    pub title: String,
    /// Session lifecycle status.
    #[serde(default)]
    pub status: ChatStatus,
    /// Agent mode used (e.g. "agent", "code", "research").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// `session_id` of the parent session when this is a subagent task
    /// conversation; `None` for root sessions. See the struct doc comment
    /// for why this duplicates the spec-native `SubagentTrajectoryRef`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_session_id: Option<String>,
    /// When this session was first created (UTC).
    pub created_at: DateTime<Utc>,
    /// When this session was last saved (UTC).
    pub updated_at: DateTime<Utc>,
    /// The directory the session worked in, as an absolute path; see
    /// [`crate::working_directory`]. `None` for a session saved before it
    /// was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<String>,
    /// Where the session was started: `terminal`, `headless`, `editor`,
    /// `imported`. `None` for a session saved before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The person's labels for it ([`crate::library::normalise_labels`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

impl SvenSessionMeta {
    /// The key this metadata nests under inside `Trajectory.extra`.
    pub const EXTRA_KEY: &'static str = "sven";

    /// Construct fresh metadata: `status = Active`, no mode/parent, both
    /// timestamps set to now, working in the process's working directory.
    pub fn new(title: impl Into<String>) -> Self {
        let now = Utc::now();
        Self {
            title: title.into(),
            status: ChatStatus::default(),
            mode: None,
            parent_session_id: None,
            created_at: now,
            updated_at: now,
            working_directory: crate::working_directory::current(),
            origin: None,
            labels: Vec::new(),
        }
    }

    /// Touch `updated_at` to the current time.
    pub fn touch(&mut self) {
        self.updated_at = Utc::now();
    }

    /// Extract sven's metadata from `trajectory.extra.sven`, if present and
    /// well-formed. Returns `None` for a trajectory with no `extra`, no
    /// `extra.sven` key, or a malformed value there.
    pub fn from_trajectory(trajectory: &Trajectory) -> Option<Self> {
        let extra = trajectory.extra.as_ref()?;
        let sven_value = extra.get(Self::EXTRA_KEY)?;
        serde_json::from_value(sven_value.clone()).ok()
    }

    /// Insert (or replace) this metadata at `trajectory.extra.sven`,
    /// creating `extra` as a JSON object if it was absent or not an object.
    /// Other keys already present under `extra` are preserved.
    pub fn apply_to_trajectory(&self, trajectory: &mut Trajectory) {
        let extra = trajectory
            .extra
            .get_or_insert_with(|| Value::Object(Map::new()));
        if !extra.is_object() {
            *extra = Value::Object(Map::new());
        }
        let value = serde_json::to_value(self).expect("SvenSessionMeta always serializes");
        extra
            .as_object_mut()
            .expect("just ensured object")
            .insert(Self::EXTRA_KEY.to_string(), value);
    }
}
