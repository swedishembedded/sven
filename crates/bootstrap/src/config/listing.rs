// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the instruction
// catalog of an LLM coding agent from taxing every request for its clients.
// If your team needs expertise in agent context budgets then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The `skills`, `subagents` and `knowledge` sections: how much of each entry
//! of that catalog the system prompt carries, and which skills a session may
//! use at all.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sven_turn::instructions::ListingDisclosure;

/// `skills`, `subagents` and `knowledge`: the three sections have one shape.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ListingConfig {
    /// `full` lists every entry's whole metadata in the system prompt.
    /// `deferred` lists a name and a short summary per entry (counts above 50
    /// entries) and leaves the details to the tool that serves the catalog.
    /// See `docs/internals/instruction-disclosure.md`.
    pub disclosure: ListingDisclosure,
}

/// How long a host that opens many sessions (`sven rc`) keeps the skills its
/// signed-in server offers for the sessions that open next.
const SERVED_REUSE_SECS: u64 = 300;

/// The `skills` section: the listing, and which kinds of skill are kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SkillsConfig {
    /// Read and kept so a file that sets it still loads; it changes nothing:
    /// skills are always listed as an index, their details through the
    /// `skill` tool (SL-SPEC-011 R-08).
    pub disclosure: ListingDisclosure,
    /// The kinds of place a session's skills may come from (`system`,
    /// `home`, `project`, `ancestor`, `served`); a skill found anywhere else
    /// is neither listed nor loadable. Absent keeps every skill found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origins: Option<Vec<sven_workspace::SkillOrigin>>,
    /// Seconds a host that opens many sessions (`sven rc`) reuses the skills
    /// its signed-in server offers after reading them, instead of reading
    /// every file again for each session. A skill the person withdraws stays
    /// listed to the sessions that open within this time (the server still
    /// refuses to serve it); `0` reads for every session.
    pub served_reuse_secs: u64,
    /// Offer the skills and agents carried in the sven binary (SL-SPEC-011
    /// BLT-4). `false` leaves them out at every scope that sets it.
    pub builtin: bool,
}

impl Default for SkillsConfig {
    fn default() -> Self {
        Self {
            disclosure: ListingDisclosure::default(),
            origins: None,
            served_reuse_secs: SERVED_REUSE_SECS,
            builtin: true,
        }
    }
}
