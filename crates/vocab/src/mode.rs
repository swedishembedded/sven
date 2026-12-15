// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! [`AgentMode`], the agent's operating mode as named on the command line and
//! in the event stream.
//!
//! Swedish Embedded AB implements solutions for controlling what an AI agent
//! may do in each phase of work for its clients. If your team needs expertise
//! in agent operating modes and tool-permission profiles, you can procure our
//! services by sending an email to info@swedishembedded.com.

/// The agent's current operating mode, selectable via `--mode`/`/mode`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    clap::ValueEnum,
    schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum AgentMode {
    /// Pure research - read-only tools, no writes
    Research,
    /// Generate a structured plan, no code changes
    Plan,
    /// Full agent with read/write tools
    Agent,
}

impl AgentMode {
    /// Every mode, in the order the user is told about them.
    pub const ALL: [Self; 3] = [Self::Research, Self::Plan, Self::Agent];

    /// The mode whose [`Display`](std::fmt::Display) form is `name`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.to_string() == name)
    }

    /// The mode `name` names, or the refusal that names the modes there are.
    ///
    /// # Errors
    ///
    /// [`UnknownMode`] for any other word, the removed `chat` and `sdlc`
    /// included.
    pub fn parse(name: &str) -> Result<Self, UnknownMode> {
        Self::from_name(name).ok_or_else(|| UnknownMode(name.to_string()))
    }
}

/// A word that names no [`AgentMode`]; its message lists the ones that exist,
/// the same way for every place a mode is typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownMode(String);

impl std::fmt::Display for UnknownMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unknown mode {:?}: the modes are {}",
            self.0,
            AgentMode::ALL.map(|mode| mode.to_string()).join(", ")
        )
    }
}

impl std::error::Error for UnknownMode {}

impl std::fmt::Display for AgentMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AgentMode::Research => write!(f, "research"),
            AgentMode::Plan => write!(f, "plan"),
            AgentMode::Agent => write!(f, "agent"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A workflow step's `mode=` directive names one of the three modes; the
    /// removed `chat` and `sdlc` (and any other word) select nothing.
    #[test]
    fn a_step_mode_names_research_plan_or_agent_only() {
        assert_eq!(AgentMode::from_name("research"), Some(AgentMode::Research));
        assert_eq!(AgentMode::from_name("plan"), Some(AgentMode::Plan));
        assert_eq!(AgentMode::from_name("agent"), Some(AgentMode::Agent));
        for removed in ["chat", "sdlc", "Research", ""] {
            assert_eq!(AgentMode::from_name(removed), None, "{removed}");
            let refusal = AgentMode::parse(removed).unwrap_err().to_string();
            for kept in ["research", "plan", "agent"] {
                assert!(refusal.contains(kept), "{removed}: {refusal}");
            }
        }
    }
}
