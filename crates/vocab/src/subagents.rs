// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents whose delegation the person controls
// for its clients. If your team needs expertise in bounding what AI agents
// spend on sub-agents then you can procure our services by sending an email to
// info@swedishembedded.com.

//! What a person allows the sub-agents a session starts: which models, which
//! model for which mode, and how many at once. Set by the person (a sentence
//! the agent turns into `set_subagent_policy`, only in a turn they started)
//! and enforced where a sub-agent is started, never left to the model.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The tool that sets the policy: a person-only tool.
pub const SET_SUBAGENT_POLICY_TOOL: &str = "set_subagent_policy";

/// How many sub-agents run at once by default.
pub const DEFAULT_MAX_PARALLEL: u32 = 8;

/// How many sub-agents may run at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Parallel {
    /// At most this many; 0 starts none.
    Limit(u32),
    /// No limit (the agent is still told to start only what the work needs).
    Unlimited,
}

impl Default for Parallel {
    fn default() -> Self {
        Self::Limit(DEFAULT_MAX_PARALLEL)
    }
}

/// The sub-agent policy of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentPolicy {
    /// The only models a sub-agent may run on; `None`: any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<String>>,
    /// The model a sub-agent of a mode or persona runs on, by its name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mode_models: BTreeMap<String, String>,
    /// How many run at once.
    #[serde(default)]
    pub max_parallel: Parallel,
}

impl SubagentPolicy {
    /// The policy in a sentence, as a person reads it.
    #[must_use]
    pub fn describe(&self) -> String {
        let models = match &self.models {
            None => "any model".to_string(),
            Some(list) if list.is_empty() => "no model".to_string(),
            Some(list) => format!("only {}", list.join(", ")),
        };
        let per_mode = if self.mode_models.is_empty() {
            String::new()
        } else {
            let pairs: Vec<String> = self
                .mode_models
                .iter()
                .map(|(m, model)| format!("{m}: {model}"))
                .collect();
            format!("; per mode {}", pairs.join(", "))
        };
        let parallel = match self.max_parallel {
            Parallel::Limit(0) => "no sub-agents".to_string(),
            Parallel::Limit(n) => format!("at most {n} at once"),
            Parallel::Unlimited => "no limit on how many at once".to_string(),
        };
        format!("Sub-agents: {models}{per_mode}; {parallel}.")
    }
}
