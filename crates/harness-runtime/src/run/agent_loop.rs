// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The state of an `agent` step's loop, as the run state records it.
//!
//! The machine drives the loop; what it has to remember between turns lives
//! here, in the run state, so a checkpoint carries a loop in the middle of
//! its rounds.
//!
//! Swedish Embedded AB implements programmable, data-defined agent harnesses
//! for its clients. If your team needs expertise in declarative agent
//! workflow languages then you can procure our services by sending an email
//! to info@swedishembedded.com.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sven_hsm::ToolCallId;

use super::approval::HeldCall;

/// The agent step's in-flight model↔tool loop.
///
/// Mirrors the machines' `LoopState` in miniature: a harness agent step has
/// a fixed tool allowlist, no all-tools fallback, and no schema demand —
/// the plan's agent primitive is exactly this loop and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AgentLoop {
    /// The agent step's id.
    pub step: String,
    /// The thread the loop runs in (`harness.<plan name>`).
    pub thread: String,
    /// The step's tool allowlist.
    pub tools: Vec<String>,
    /// Calls proposed by the last turn, not yet settled.
    pub pending: Vec<ToolCallId>,
    /// Model turns spent in this loop so far.
    pub rounds: u64,
    /// `true` when the step declared no tool list: the session's agent-mode
    /// tools are open to it and `tools` is empty. `false` when `tools` is
    /// an explicit allowlist, which is also enforced on proposed calls.
    #[serde(default)]
    pub open: bool,
    /// Proposed calls the machine answered itself (call id to the result
    /// text): refusals, and the variable tools it serves. Drained into the
    /// next turn, which appends them to the conversation.
    #[serde(default)]
    pub answered: BTreeMap<String, String>,
    /// The variables the step was granted, which the machine's variable
    /// tools serve.
    #[serde(default)]
    pub grants: BTreeMap<String, sven_harness_spec::vars::VarAccess>,
    /// The calls the last turn proposed and the step admitted (call id to
    /// call): what a call the permission gate holds for approval is run as
    /// once it is approved.
    #[serde(default)]
    pub calls: BTreeMap<String, HeldCall>,
    /// The model role that answers the loop's turns.
    #[serde(default)]
    pub role: Option<String>,
    /// Where the loop records how it ended.
    #[serde(default)]
    pub stop_as: Option<String>,
    /// The fact holding the calls the step may still make.
    #[serde(default)]
    pub pool: Option<String>,
    /// The repeated answers that end the loop.
    #[serde(default)]
    pub max_repeats: Option<u32>,
    /// How many times each (call, answer) pair has been seen this loop.
    #[serde(default)]
    pub repeats: BTreeMap<String, u32>,
    /// Why the loop ends once the calls in flight settle (`tool_cap`,
    /// `repetition`).
    #[serde(default)]
    pub ending: Option<String>,
    /// The decoding settings of the step's turns.
    #[serde(default)]
    pub decoding: sven_vocab::TurnDecoding,
}
