// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A gate whose verdict a person gives: what the document says, and the step
//! it lowers to.
//!
//! The gate is written `gates: <name>: {person: {instructions, evidence, role}}`.
//! Wherever a gate may be checked it lowers to a `person` step: the run waits
//! for the answer, which arrives as an input event and is stored as the
//! gate's typed result (`gates.<name>.verdict`, `.findings`, `.by`,
//! `.passed`, `.detail`).
//!
//! Swedish Embedded AB implements solutions for putting a person's judgement
//! inside an automated agent workflow for its clients. If your team needs
//! expertise in supervised agent work then you can procure our services by
//! sending an email to info@swedishembedded.com.

use serde::{Deserialize, Serialize};

/// `gates: <name>: {person: {...}}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonGate {
    /// Human documentation.
    #[serde(default)]
    pub description: Option<String>,
    /// What the person is asked.
    pub person: PersonAsk,
}

/// What a person gate shows the person.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonAsk {
    /// What to judge and how: a template over inputs and earlier outputs.
    pub instructions: String,
    /// What to look at: workspace paths or references, templates.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// The role whose holders may decide, an identifier ([`is_role`]). The
    /// engine only carries it; a host routes the question by it.
    #[serde(default)]
    pub role: Option<String>,
}

/// Whether `role` is a role identifier: a lowercase letter, then at most 63
/// lowercase letters, digits, `.`, `_` or `-`.
pub(crate) fn is_role(role: &str) -> bool {
    let mut chars = role.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && role.len() <= 64
        && chars
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// `person`: wait for a person's verdict.
///
/// The run parks with nothing in flight until an answer for `gate` arrives;
/// its typed result is stored under the step (and `store_as`), and the walk
/// continues at `then`, `on_reject` or `on_block` by the verdict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonStepSpec {
    /// The gate's name, which an answer names.
    pub gate: String,
    /// What the person is asked (a template).
    pub instructions: String,
    /// What they are pointed at (templates).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<String>,
    /// The role that decides, when the gate names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Where the typed result is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_as: Option<String>,
    /// Where an acceptance continues.
    pub then: String,
    /// Where a rejection continues: a repair turn, or the task's failure.
    pub on_reject: String,
    /// Where a block continues: the run's end.
    pub on_block: String,
}
