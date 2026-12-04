// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What is known about whether a unit helps, and the state its host gave it.
//!
//! A unit's evidence log is append-only: whoever measured a run that used the
//! unit records the outcome, how strong the verdict was, the trajectory it
//! came from and the environment it ran in. The unit's state (candidate,
//! provisional, active, stale, retired) is the host's decision alone, made
//! against the lifecycle revision the host read, so a decision is never made
//! on evidence the host did not see. Repetition is not evidence: a unit an
//! agent wrote, or one imported, becomes active only on a verified verdict
//! that it helped.
//!
//! Swedish Embedded AB implements agent memory that is promoted on measured
//! evidence, for its clients. If your team needs expertise in agents that
//! learn without believing everything they repeat then you can procure our
//! services by sending an email to info@swedishembedded.com.

use serde::{Deserialize, Serialize};

use crate::UnitAnchor;

/// The longest trajectory id or environment fingerprint, in bytes.
pub const MAX_EVIDENCE_REF_BYTES: usize = 256;

/// The state a host gave a unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitState {
    /// Stored, not yet judged. Every unit starts here.
    #[default]
    Candidate,
    /// Used on trial while evidence is gathered.
    Provisional,
    /// Relied on.
    Active,
    /// Once relied on; what it says may no longer hold.
    Stale,
    /// Withdrawn for good. Final.
    Retired,
}

/// What a measured run showed about the unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceOutcome {
    /// The run did better with the unit.
    Helped,
    /// The run did worse with the unit.
    Hurt,
    /// No difference was found.
    Neutral,
}

/// How strong the verdict behind an outcome is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerdictStrength {
    /// A check the agent could not influence decided it (tests, a verifier,
    /// an examination).
    Verified,
    /// A person or a model judged it.
    Judged,
    /// It was only observed (the unit was in context when the run succeeded).
    Observed,
}

/// Evidence as submitted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewUnitEvidence {
    /// The unit, at the revision the run read it.
    pub target: UnitAnchor,
    /// What the run showed.
    pub outcome: EvidenceOutcome,
    /// How strong the verdict is.
    pub strength: VerdictStrength,
    /// The trajectory the outcome was measured on.
    pub trajectory_id: String,
    /// The environment the run ran in (an image digest, a configuration
    /// digest), so outcomes from different environments are told apart.
    pub environment_fingerprint: String,
}

/// Evidence as stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitEvidence {
    /// The caller that recorded it.
    pub author: String,
    /// What was submitted.
    pub content: NewUnitEvidence,
    /// The unit's lifecycle revision once this evidence was recorded.
    pub resulting_revision: u64,
}

/// A unit's state, its evidence and the revision both are at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitLifecycle {
    /// The unit.
    pub target: UnitAnchor,
    /// Its state.
    pub state: UnitState,
    /// Counts every evidence record and state change; 0 for a unit nobody
    /// has recorded anything about. A state change names the revision its
    /// author read.
    pub revision: u64,
    /// Its evidence, oldest first.
    pub evidence: Vec<UnitEvidence>,
}

impl UnitLifecycle {
    /// Whether the newest verified verdict says the unit helped.
    #[must_use]
    pub fn verified_to_help(&self) -> bool {
        self.evidence
            .iter()
            .rev()
            .find(|e| e.content.strength == VerdictStrength::Verified)
            .is_some_and(|e| e.content.outcome == EvidenceOutcome::Helped)
    }
}

/// A host's decision about a unit's state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateChange {
    /// The unit.
    pub target: UnitAnchor,
    /// The state it moves to.
    pub to: UnitState,
    /// The lifecycle revision the decision was made on.
    pub expected_revision: u64,
}

impl NewUnitEvidence {
    /// Checks the references the evidence carries.
    ///
    /// # Errors
    /// A trajectory id or environment fingerprint that is empty or longer
    /// than [`MAX_EVIDENCE_REF_BYTES`].
    pub fn validate(&self) -> Result<(), crate::MemoryError> {
        for (field, value) in [
            ("trajectory_id", &self.trajectory_id),
            ("environment_fingerprint", &self.environment_fingerprint),
        ] {
            if value.is_empty() || value.len() > MAX_EVIDENCE_REF_BYTES {
                return Err(crate::MemoryError::InvalidInput(format!(
                    "{field} must be 1..={MAX_EVIDENCE_REF_BYTES} bytes"
                )));
            }
        }
        Ok(())
    }
}
