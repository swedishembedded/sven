// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The goal of the agent step that runs, as the run state records it.
//!
//! The machine's goal handlers read and write it; it lives in the run state
//! so a checkpoint carries the goal, the turn being taken toward it and the
//! check in flight, and a resumed run goes on from them.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use serde::{Deserialize, Serialize};
use sven_hsm::ToolCallId;
use sven_machines::machines::goal::TurnRecord;
use sven_vocab::goal::Goal;

/// An agent step's goal while the step runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepGoalState {
    /// The agent step whose goal it is.
    pub step: String,
    /// The goal, as the policy and the person left it.
    pub goal: Goal,
    /// What the goal turn being taken did.
    #[serde(default)]
    pub turn: TurnRecord,
    /// The check's tool call, while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checking: Option<ToolCallId>,
    /// How many checks have been started: each gets a call id of its own.
    #[serde(default)]
    pub checks: u32,
    /// A person cleared the goal: the step ends as a plain agent step.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cleared: bool,
    /// A person marked it met (already recorded as their decision).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub decided: bool,
    /// The agent's last answer: the step's result once the goal is met.
    #[serde(default)]
    pub text: String,
    /// How the agent's last turn ended.
    #[serde(default)]
    pub stop: String,
}
