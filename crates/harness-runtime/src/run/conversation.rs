// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a run keeps of a message step whose turns the conversation's agent
//! takes, and of a step that rests Blocked.
//!
//! Both live in the run state, so a checkpoint carries a step in the middle
//! of its turns and a host that restarts finds a Blocked loop Blocked.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde::{Deserialize, Serialize};
use sven_vocab::goal::Goal;
use sven_vocab::loop_plan::PromptKind;

/// The turn of the conversation's agent that a step has in flight, or was
/// last in flight when the run rests mid-step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationTurn {
    /// The `agent` step the turn belongs to (its prompt, repair or fill).
    pub step: String,
    /// What the prompt in flight is.
    pub kind: PromptKind,
    /// Which attempt of the step's task this is, from 1.
    pub attempt: u64,
    /// How many prompts the attempt has sent, the one in flight included.
    pub turn: u32,
    /// The goal policy that decides a step without checks: the model's
    /// verdict against what is true when the step is done (DON-8, DON-9).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<Goal>,
    /// How many answers to the verdict turn were not a valid verdict.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub asks: u32,
    /// The model's last working answer: what the step stores when it ends.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// The model called a tool in the working turn the verdict turn follows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acted: bool,
    /// How the working turn stopped.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stop: String,
    /// The fill turn comes before the step's own prompt (a step about to read
    /// a field that has no value, FLD-6): the step begins when it ends.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub before_step: bool,
    /// The fields a fill turn asked for.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// A step that cannot go on without a person (BLK-1, BLK-2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockedStep {
    /// The step the run rests at.
    pub step: String,
    /// The authored task it belongs to, when it belongs to one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The item of a loop the step runs for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// Why, in one sentence.
    pub reason: String,
    /// What shows it: the failing output, or the last answer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub evidence: String,
    /// The fields the model could not find.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
}
