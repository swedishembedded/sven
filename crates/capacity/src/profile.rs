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

/// A capacity workload profile, by the id the bench repository gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    /// Connected `sven rc` hosts doing no work.
    Wk003,
    /// Hosts whose client completes the bench task with the mock provider.
    Wk004,
    /// Resident hosted hosts.
    Wk005,
    /// Hosted hosts answering a conversation's message.
    Wk006,
}

impl Profile {
    /// # Errors
    ///
    /// `id` is not one of WK-003 .. WK-006.
    pub fn parse(id: &str) -> Result<Self, String> {
        match id {
            "WK-003" => Ok(Self::Wk003),
            "WK-004" => Ok(Self::Wk004),
            "WK-005" => Ok(Self::Wk005),
            "WK-006" => Ok(Self::Wk006),
            other => Err(format!(
                "{other} is not a profile of this tool (WK-003, WK-004, WK-005, WK-006)"
            )),
        }
    }

    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Wk003 => "WK-003",
            Self::Wk004 => "WK-004",
            Self::Wk005 => "WK-005",
            Self::Wk006 => "WK-006",
        }
    }

    /// The profile's workload operation, as the profile file names it.
    #[must_use]
    pub fn operation(self) -> &'static str {
        match self {
            Self::Wk003 => "sven_presence",
            Self::Wk004 => "sven_turn",
            Self::Wk005 => "hosted_agent_resident",
            Self::Wk006 => "hosted_agent_turn",
        }
    }

    /// Which sign-in an instance of this profile needs.
    #[must_use]
    pub fn login_kind(self) -> LoginKind {
        match self {
            Self::Wk003 | Self::Wk004 => LoginKind::StartCredential,
            Self::Wk005 | Self::Wk006 => LoginKind::Hosted,
        }
    }
}
