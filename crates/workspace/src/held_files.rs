// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

//! The files of a skill that is held in memory, by path relative to it.

use std::collections::BTreeMap;
use std::sync::Arc;

/// The files of one held skill, by their path relative to the skill
/// (`SKILL.md`, `references/west.md`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct HeldFiles {
    pub(crate) files: BTreeMap<String, Arc<[u8]>>,
}

impl HeldFiles {
    /// The bytes of one file.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(AsRef::as_ref)
    }

    /// The files other than `SKILL.md`, sorted.
    #[must_use]
    pub fn bundled(&self) -> Vec<String> {
        self.files
            .keys()
            .filter(|p| !p.eq_ignore_ascii_case("SKILL.md"))
            .cloned()
            .collect()
    }
}
