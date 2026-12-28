// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

//! A definition discovery found and did not take, with the reason
//! (SL-SPEC-011 DSC-2): the one record every reader of definitions uses.

use sven_catalog::{Candidate, Kind, References};

use crate::skill_origin::SkillOrigin;

/// A definition discovery found and did not take, with the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub kind: Kind,
    pub origin: SkillOrigin,
    /// The command, skill command or agent name it would have had.
    pub path: String,
    pub reason: String,
}

impl Refused {
    /// The refused definition as a candidate: unavailable, with its reason,
    /// so diagnostics can show it.
    #[must_use]
    pub fn candidate(&self) -> Candidate {
        Candidate {
            kind: self.kind,
            origin: self.origin.catalog(),
            path: self.path.clone(),
            namespace: None,
            name: self
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&self.path)
                .to_string(),
            description: String::new(),
            outcome: None,
            revision: String::new(),
            needs: sven_catalog::Needs::default(),
            references: References::default(),
            arguments: Vec::new(),
            runs_remotely: true,
            depth: 0,
            refusals: vec![self.reason.clone()],
            relevant: false,
        }
    }
}
