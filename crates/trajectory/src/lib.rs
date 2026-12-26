// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent records that feed offline data
// processing for its clients. If your team needs expertise in agent
// trajectory formats then you can procure our services by sending an email
// to info@swedishembedded.com.
//! sven's ATIF trajectories, built the one way sven builds them: the turn
//! assembler ([`StepAssembler`]) over model messages, and a conversation's
//! journal turned into a trajectory with it ([`journal::trajectory`],
//! SL-SPEC-004 D-34). Pure: no file, clock or network, so it runs natively
//! and as WebAssembly.

mod call_records;
mod compaction_details;
pub mod journal;
pub mod step_ledger;
pub mod step_request;
mod steps;
pub mod tool_invocation;
pub mod trace_images;

pub use compaction_details::ContextCompactionDetails;
pub use steps::{messages_to_steps, StepAssembler};

/// The key under `extra.sven` of a step that keeps the reply exactly as the
/// model's server sent it.
pub const SAMPLED_KEY: &str = "sampled";

/// The `extra.sven` keys of a step that marks a context rewrite.
pub mod rewrite_keys {
    /// How many leading messages of the previous request's history the next
    /// request kept.
    pub const KEPT_KEY: &str = "kept";
    /// The digest of the replaced span.
    pub const REPLACED_SHA256_KEY: &str = "replaced_sha256";
    /// What followed the kept messages.
    pub const REPLACEMENT_KEY: &str = "replacement";
}

/// The ATIF schema version string this module writes and expects to read.
pub const ATIF_SCHEMA_VERSION: &str = "ATIF-v1.7";

/// Default `AgentProfile.name` for trajectories sven produces.
pub const AGENT_NAME: &str = "sven";

/// Build a default [`atif::AgentProfile`] for a fresh trajectory: `name = "sven"`,
/// `version` = this crate's own package version, which is `version.workspace
/// = true` in `crates/trajectory/Cargo.toml` - i.e. the sven release
/// version (`[workspace.package].version` in the root `Cargo.toml`), not an
/// independently-versioned library crate. Callers embedding a *different*
/// binary's trajectory (e.g. a subagent that could in principle run a
/// different sven build) should still build their own `AgentProfile` instead
/// of relying on this default; this is the reasonable default for the common
/// case where the running process is that binary.
pub fn default_agent_profile() -> atif::AgentProfile {
    atif::AgentProfile::new(AGENT_NAME, env!("CARGO_PKG_VERSION"))
}
