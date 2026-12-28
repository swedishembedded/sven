// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent workflows a conversation can find
// and run by their purpose, for its clients. If your team needs expertise in
// reusable agent workflows then you can procure our services by sending an
// email to info@swedishembedded.com.

//! Loops a session can find (SL-SPEC-011 LOP-1): harness packages in the
//! `loops/` directory of every configuration directory
//! (`.agents/loops/<name>/harness.yaml`), carried in the binary, or defined
//! by the conversation agent in its session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::refused::Refused;
use crate::skill_origin::{origin_of_dir, walk_base, SkillOrigin, CONFIG_DIRS};
use crate::skills::{build_sorted_search_dirs, system_roots, MAX_SKILL_FILE_BYTES};

/// The file a loop package's directory holds.
pub const LOOP_DOCUMENT: &str = "harness.yaml";

/// Where a loop's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopSource {
    /// A package directory on disk.
    Dir(PathBuf),
    /// A package held in memory, by path relative to it (`harness.yaml`,
    /// `skills/x/SKILL.md`): a built-in.
    Held(BTreeMap<String, Arc<[u8]>>),
    /// A single harness document the conversation agent wrote.
    Document(String),
}

/// One loop a session can find.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopInfo {
    /// Its name: the package directory's name.
    pub name: String,
    /// What it is for: the document's `description`, else its `name`.
    pub description: String,
    pub origin: SkillOrigin,
    pub source: LoopSource,
}

impl LoopInfo {
    /// The harness document's text.
    #[must_use]
    pub fn document(&self) -> Option<String> {
        match &self.source {
            LoopSource::Dir(dir) => std::fs::read_to_string(dir.join(LOOP_DOCUMENT)).ok(),
            LoopSource::Held(files) => files
                .get(LOOP_DOCUMENT)
                .and_then(|b| std::str::from_utf8(b).ok())
                .map(str::to_string),
            LoopSource::Document(text) => Some(text.clone()),
        }
    }
}

/// What a harness document says about itself, read without compiling it.
fn describe(document: &str, fallback: &str) -> Result<String, String> {
    let value: serde_yaml::Value =
        serde_yaml::from_str(document).map_err(|e| format!("{LOOP_DOCUMENT}: {e}"))?;
    let text = |key: &str| {
        value
            .get(key)
            .and_then(serde_yaml::Value::as_str)
            .map(str::trim)
    };
    Ok(text("description")
        .filter(|d| !d.is_empty())
        .or_else(|| text("name"))
        .unwrap_or(fallback)
        .to_string())
}

/// A loop the conversation agent defined in its session, from its document.
///
/// # Errors
///
/// The reason, when the document is not YAML.
pub fn session_loop(name: &str, document: &str) -> Result<LoopInfo, String> {
    Ok(LoopInfo {
        name: name.to_string(),
        description: describe(document, name)?,
        origin: SkillOrigin::Session,
        source: LoopSource::Document(document.to_string()),
    })
}

/// The loops carried in the binary, by path under `loops/`
/// (`review/harness.yaml`).
#[must_use]
pub fn held_loops(files: &BTreeMap<String, Arc<[u8]>>) -> (Vec<LoopInfo>, Vec<Refused>) {
    let mut by_name: BTreeMap<String, BTreeMap<String, Arc<[u8]>>> = BTreeMap::new();
    for (path, bytes) in files {
        if let Some((name, rel)) = path.split_once('/') {
            by_name
                .entry(name.to_string())
                .or_default()
                .insert(rel.to_string(), Arc::clone(bytes));
        }
    }
    let mut loops = Vec::new();
    let mut refused = Vec::new();
    for (name, files) in by_name {
        let text = files
            .get(LOOP_DOCUMENT)
            .and_then(|b| std::str::from_utf8(b).ok())
            .map(str::to_string);
        match text
            .ok_or_else(|| format!("no {LOOP_DOCUMENT}"))
            .and_then(|t| describe(&t, &name))
        {
            Ok(description) => loops.push(LoopInfo {
                name,
                description,
                origin: SkillOrigin::Builtin,
                source: LoopSource::Held(files),
            }),
            Err(reason) => refused.push(Refused {
                kind: sven_catalog::Kind::Loop,
                origin: SkillOrigin::Builtin,
                path: name,
                reason,
            }),
        }
    }
    (loops, refused)
}

fn scan(
    root: &Path,
    origin: SkillOrigin,
    out: &mut BTreeMap<String, LoopInfo>,
    refused: &mut Vec<Refused>,
) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        let Some(name) = dir.file_name().and_then(|n| n.to_str()).map(str::to_string) else {
            continue;
        };
        let document = dir.join(LOOP_DOCUMENT);
        if !document.is_file() {
            continue;
        }
        let size = document.metadata().map(|m| m.len()).unwrap_or(0);
        let described = if size > MAX_SKILL_FILE_BYTES {
            Err(format!(
                "{LOOP_DOCUMENT} is larger than {MAX_SKILL_FILE_BYTES} bytes"
            ))
        } else {
            std::fs::read_to_string(&document)
                .map_err(|e| e.to_string())
                .and_then(|t| describe(&t, &name))
        };
        match described {
            Ok(description) => {
                out.insert(
                    name.clone(),
                    LoopInfo {
                        name,
                        description,
                        origin,
                        source: LoopSource::Dir(dir),
                    },
                );
            }
            Err(reason) => refused.push(Refused {
                kind: sven_catalog::Kind::Loop,
                origin,
                path: name,
                reason,
            }),
        }
    }
}

/// The loops of the system roots (when `include_system`), the ancestors,
/// the home and the project, narrowest last so it wins.
#[must_use]
pub fn discover_loops_anchored(
    project_root: Option<&Path>,
    home: Option<&Path>,
    include_system: bool,
    refused: &mut Vec<Refused>,
) -> Vec<LoopInfo> {
    let mut found = BTreeMap::new();
    if include_system {
        for root in system_roots("loops") {
            scan(&root, SkillOrigin::System, &mut found, refused);
        }
    }
    let base = walk_base(project_root);
    for dir in &build_sorted_search_dirs(project_root, home) {
        let origin = origin_of_dir(dir, &base, home);
        for config in CONFIG_DIRS {
            scan(&dir.join(config).join("loops"), origin, &mut found, refused);
        }
    }
    found.into_values().collect()
}

/// A loop as a catalog candidate.
#[must_use]
pub fn loop_candidate(info: &LoopInfo) -> sven_catalog::Candidate {
    use sha2::{Digest, Sha256};
    let revision = format!(
        "{:x}",
        Sha256::digest(info.document().unwrap_or_default().as_bytes())
    );
    sven_catalog::Candidate {
        kind: sven_catalog::Kind::Loop,
        origin: info.origin.catalog(),
        path: info.name.clone(),
        namespace: None,
        name: info.name.clone(),
        description: info.description.clone(),
        outcome: None,
        revision,
        needs: sven_catalog::Needs::default(),
        references: sven_catalog::References::default(),
        arguments: Vec::new(),
        runs_remotely: true,
        depth: 0,
        refusals: Vec::new(),
        relevant: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_are_found_in_every_configuration_directory_with_their_description() {
        let tmp = tempfile::TempDir::new().unwrap();
        let project = tmp.path().join("p");
        let dir = project.join(".agents/loops/cra-research");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(LOOP_DOCUMENT),
            "api_version: \"2\"\nname: cra-research\ndescription: Research the CRA duties of a repository\n",
        )
        .unwrap();
        let broken = project.join(".sven/loops/broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join(LOOP_DOCUMENT), "a: [").unwrap();
        let mut refused = Vec::new();
        let loops = discover_loops_anchored(Some(&project), None, false, &mut refused);
        assert_eq!(loops.len(), 1);
        assert_eq!(
            loops[0].description,
            "Research the CRA duties of a repository"
        );
        assert_eq!(loops[0].origin, SkillOrigin::Project);
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].path, "broken");
        let defined = session_loop("mine", "name: mine\n").unwrap();
        assert_eq!(defined.document().unwrap(), "name: mine\n");
    }
}
