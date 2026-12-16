// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The workload profiles this tool runs.

use crate::logins::LoginKind;

/// A capacity workload profile, by the id SE-CAP-001 appendix C gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// An interactive sven client: a connected `sven rc` host and the
    /// headless mock-model turns of a bench task beside it.
    Wk003,
    /// Resident hosted hosts.
    Wk004,
    /// Hosted hosts answering a conversation's message.
    Wk005,
    /// Headless turns that research the web through a stub.
    Wk007,
    /// Headless turns that call iris' knowledge tools over MCP.
    Wk008,
    /// Headless turns that read and search documents.
    Wk009,
    /// Headless turns that delegate to sub-agents running at once.
    Wk010,
}

/// What a profile's instances are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// A `sven rc` host from a start credential, with local turns beside it.
    ClientWithTurns,
    /// A `sven rc --hosted` host, resident.
    HostedResident,
    /// A `sven rc --hosted` host whose turns the server sends.
    HostedTurns,
    /// Headless local turns only: no host, no server.
    HeadlessTurns,
}

/// What the world around a headless agent turn is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surroundings {
    /// Nothing beyond the task's repository.
    Plain,
    /// A stub web server is the only host the turn may fetch from.
    StubWeb,
    /// An MCP server named `iris` is configured.
    IrisMcp,
}

impl Profile {
    /// # Errors
    ///
    /// `id` is not one of the profiles of this tool.
    pub fn parse(id: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|profile| profile.id() == id)
            .ok_or_else(|| {
                let known: Vec<&str> = Self::ALL.into_iter().map(Self::id).collect();
                format!("{id} is not a profile of this tool ({})", known.join(", "))
            })
    }

    const ALL: [Self; 7] = [
        Self::Wk003,
        Self::Wk004,
        Self::Wk005,
        Self::Wk007,
        Self::Wk008,
        Self::Wk009,
        Self::Wk010,
    ];

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Wk003 => "WK-003",
            Self::Wk004 => "WK-004",
            Self::Wk005 => "WK-005",
            Self::Wk007 => "WK-007",
            Self::Wk008 => "WK-008",
            Self::Wk009 => "WK-009",
            Self::Wk010 => "WK-010",
        }
    }

    /// The profile's workload operation, as the profile file names it.
    #[must_use]
    pub fn operation(self) -> &'static str {
        match self {
            Self::Wk003 => "sven_turn",
            Self::Wk004 => "hosted_agent_resident",
            Self::Wk005 => "hosted_agent_turn",
            Self::Wk007 => "agent_web_research",
            Self::Wk008 => "agent_iris_mcp",
            Self::Wk009 => "agent_documents",
            Self::Wk010 => "agent_subagents",
        }
    }

    #[must_use]
    pub fn shape(self) -> Shape {
        match self {
            Self::Wk003 => Shape::ClientWithTurns,
            Self::Wk004 => Shape::HostedResident,
            Self::Wk005 => Shape::HostedTurns,
            Self::Wk007 | Self::Wk008 | Self::Wk009 | Self::Wk010 => Shape::HeadlessTurns,
        }
    }

    /// Which sign-in an instance of this profile needs, if it connects to a
    /// server at all.
    #[must_use]
    pub fn login_kind(self) -> Option<LoginKind> {
        match self.shape() {
            Shape::ClientWithTurns => Some(LoginKind::StartCredential),
            Shape::HostedResident | Shape::HostedTurns => Some(LoginKind::Hosted),
            Shape::HeadlessTurns => None,
        }
    }

    /// Whether the profile's instances run turns during the hold.
    #[must_use]
    pub fn runs_turns(self) -> bool {
        !matches!(self.shape(), Shape::HostedResident)
    }

    /// Whether the turns are run by this tool (headless `sven`), not sent by
    /// the server.
    #[must_use]
    pub fn runs_local_turns(self) -> bool {
        matches!(self.shape(), Shape::ClientWithTurns | Shape::HeadlessTurns)
    }

    /// What its headless turns run in; `Plain` for a profile with none.
    #[must_use]
    pub fn surroundings(self) -> Surroundings {
        match self {
            Self::Wk007 => Surroundings::StubWeb,
            Self::Wk008 => Surroundings::IrisMcp,
            _ => Surroundings::Plain,
        }
    }

    /// Whether a turn leaves `tool-results.txt`, one line per scripted tool
    /// call of the turn (sub-agents' included): the agent profiles do.
    #[must_use]
    pub fn records_tool_results(self) -> bool {
        matches!(self.shape(), Shape::HeadlessTurns)
    }
}
