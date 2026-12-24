// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `goal:` of a task, as a document writes it. Checking and lowering it are
//! [`crate::task_goal`]'s.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use serde::Deserialize;
use serde_json::Value;

use crate::error::HarnessError;

/// The most turns a task's goal may be given, as for an interactive goal.
pub const MAX_GOAL_TURNS: u32 = 500;

/// `goal:` of a task, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskGoal {
    /// What the agent works toward: a template over inputs and earlier
    /// outputs.
    pub objective: String,
    /// The command gate that decides whether the goal is met; without one
    /// the agent's own report decides, and the goal is marked unverified.
    pub check: Option<String>,
    /// The most goal turns; the interactive default (20) when absent.
    pub max_turns: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GoalObject {
    objective: String,
    #[serde(default)]
    check: Option<String>,
    #[serde(default)]
    max_turns: Option<u32>,
}

impl TaskGoal {
    /// Reads `goal:`: an objective, or `{objective, check, max_turns}`.
    ///
    /// # Errors
    ///
    /// Any other shape, or an unknown key.
    pub fn from_value(value: Value, place: &str) -> Result<Self, HarnessError> {
        match value {
            Value::String(objective) => Ok(Self {
                objective,
                check: None,
                max_turns: None,
            }),
            object @ Value::Object(_) => {
                let goal: GoalObject = serde_json::from_value(object)
                    .map_err(|e| HarnessError::Parse(format!("{place}: goal: {e}")))?;
                Ok(Self {
                    objective: goal.objective,
                    check: goal.check,
                    max_turns: goal.max_turns,
                })
            }
            _ => Err(HarnessError::Parse(format!(
                "{place}: goal: an objective, or {{objective, check, max_turns}}"
            ))),
        }
    }
}
