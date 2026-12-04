// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes whose every run can be pinned
// to the exact instructions it ran under, for its clients. If your team needs
// expertise in reproducible agent configurations you can procure our services
// by sending an email to info@swedishembedded.com.

//! Reading a discovered skill for the model: its body, and the digest that
//! names the revision the model was given.

use std::path::Path;

use crate::skills::{parse_skill_file, MAX_SKILL_FILE_BYTES};

/// A skill as it was read for loading into a model's context.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSkill {
    /// The body after the frontmatter fence: what the model is given.
    pub body: String,
    /// The SHA-256 of the `SKILL.md` bytes the body was parsed from, as 64
    /// lowercase hex digits: the revision that was loaded.
    pub skill_md_sha256: String,
}

/// Load a skill from disk: its parsed body and the digest of the bytes it was
/// parsed from.
///
/// Re-reads the SKILL.md file so that edits made after discovery are picked up,
/// and hashes the very bytes it parses, so the digest names what the model was
/// given even when the file changes between discovery and loading.
/// Returns `None` when the file is oversized, unreadable, not UTF-8, or has
/// invalid frontmatter.
#[must_use]
pub fn load_skill_from_disk(path: &Path) -> Option<LoadedSkill> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut raw = Vec::new();
    // One byte past the cap tells an oversized file from one exactly at it,
    // whatever the file grew to after its size was looked at.
    std::fs::File::open(path)
        .ok()?
        .take(MAX_SKILL_FILE_BYTES + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_SKILL_FILE_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&raw).ok()?;
    let parsed = parse_skill_file(text)?;
    Some(LoadedSkill {
        body: parsed.body,
        skill_md_sha256: format!("{:x}", Sha256::digest(&raw)),
    })
}
