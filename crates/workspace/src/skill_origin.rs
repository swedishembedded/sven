// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes that know where their
// instructions came from, for its clients. If your team needs expertise in
// controlling what an agent is told you can procure our services by sending
// an email to info@swedishembedded.com.

//! Where a discovered skill or command was found, as a kind of place a host
//! can make policy about.

use std::path::{Path, PathBuf};

use crate::SharedSkills;

/// The configuration directories searched at every directory of the walk,
/// lowest precedence first: at one directory `.sven/` wins.
pub(crate) const CONFIG_DIRS: [&str; 5] = [".agents", ".claude", ".codex", ".cursor", ".sven"];

/// The kind of place a skill or command was found in.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SkillOrigin {
    /// A system directory (`/usr/share/sven/skills`, `/usr/local/share/...`,
    /// or the platform data directory).
    System,
    /// The home directory's own configuration directories.
    Home,
    /// The project's own configuration directories (the working directory's
    /// when there is no project).
    Project,
    /// A directory above the project or the home directory: a parent that
    /// holds several checkouts, or anything else up to `/`.
    Ancestor,
    /// Added by the host for this session (`add_served_skills`).
    Served,
    /// Proposed by an agent and not yet activated: only
    /// [`crate::proposed_skills`] lists one, and discovery never finds one.
    Proposed,
}

impl SkillOrigin {
    /// The origin's name as trajectories and configuration write it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Home => "home",
            Self::Project => "project",
            Self::Ancestor => "ancestor",
            Self::Served => "served",
            Self::Proposed => "proposed",
        }
    }
}

/// The directory a walk starts from: the project root, or the working
/// directory when there is none.
pub(crate) fn walk_base(project_root: Option<&Path>) -> PathBuf {
    project_root
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

/// The origin of what is found in the configuration directories of `dir`,
/// a directory of the walk from `base` and `home`. The project wins when the
/// project is the home directory.
pub(crate) fn origin_of_dir(dir: &Path, base: &Path, home: Option<&Path>) -> SkillOrigin {
    if dir == base {
        SkillOrigin::Project
    } else if home == Some(dir) {
        SkillOrigin::Home
    } else {
        SkillOrigin::Ancestor
    }
}

/// Keeps in `skills` only those found in one of the `allowed` kinds of place:
/// how a host's choice of origins is applied, whoever applies it.
pub fn retain_skill_origins(skills: &SharedSkills, allowed: &[SkillOrigin]) {
    let kept: Vec<_> = skills
        .get()
        .iter()
        .filter(|skill| allowed.contains(&skill.origin))
        .cloned()
        .collect();
    skills.set(kept);
}
