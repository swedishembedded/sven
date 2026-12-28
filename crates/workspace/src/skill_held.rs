// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes that run exactly the
// instructions they were pinned to, for its clients. If your team needs
// expertise in reproducible agent configurations you can procure our services
// by sending an email to info@swedishembedded.com.

//! Skills held in memory: the built-ins carried in the binary and a loop
//! package's own skills (SL-SPEC-011 BLT-2, LSK-9). They are read through
//! the same [`SkillInfo`] accessors as skills on disk, never written to a
//! discovery root, and a bundled file is found by a map lookup, so no path
//! can leave the skill.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::held_files::HeldFiles;
use crate::refused::Refused;
use crate::skill_load::LoadedSkill;
use crate::skill_origin::SkillOrigin;
use crate::skills::{parse_skill_frontmatter, SkillInfo, MAX_SKILL_FILE_BYTES};

impl SkillInfo {
    /// The skill's body and the digest of the `SKILL.md` bytes it was
    /// parsed from: re-read from disk for a skill on disk, from the held
    /// bytes for a held one.
    #[must_use]
    pub fn load(&self) -> Option<LoadedSkill> {
        match &self.held {
            Some(held) => load_bytes(held.get("SKILL.md")?),
            None => crate::skill_load::load_skill_from_disk(&self.skill_md_path),
        }
    }

    /// Whether the skill is held in memory (built-in or a loop's own).
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// One bundled file of a held skill. `None` for a skill on disk and for
    /// a path that is not one of its files.
    #[must_use]
    pub fn read_held(&self, path: &str) -> Option<&[u8]> {
        let path = path.trim_start_matches("./");
        self.held.as_ref()?.get(path)
    }
}

pub(crate) fn load_bytes(raw: &[u8]) -> Option<LoadedSkill> {
    use sha2::{Digest, Sha256};
    if raw.len() as u64 > MAX_SKILL_FILE_BYTES {
        return None;
    }
    let text = std::str::from_utf8(raw).ok()?;
    let parsed = parse_skill_frontmatter(text).ok()?;
    Some(LoadedSkill {
        body: parsed.body,
        skill_md_sha256: format!("{:x}", Sha256::digest(raw)),
    })
}

/// The skills in `files`, a tree of skills by path under one skills root
/// (`zephyr/SKILL.md`, `zephyr/build/SKILL.md`, `zephyr/references/a.md`).
/// Each directory with a `SKILL.md` is a skill; its files are those under
/// it that belong to no deeper skill. `root` names the tree in displays
/// (`builtin:` or the package); nothing is read from it.
#[must_use]
pub fn held_skills(
    files: &BTreeMap<String, Arc<[u8]>>,
    origin: SkillOrigin,
    root: &Path,
) -> (Vec<SkillInfo>, Vec<Refused>) {
    let skill_dirs: Vec<String> = files
        .keys()
        .filter_map(|p| {
            let (dir, name) = p.rsplit_once('/')?;
            name.eq_ignore_ascii_case("SKILL.md")
                .then(|| dir.to_string())
                .filter(|d| !d.is_empty() && plain(d))
        })
        .collect();
    let mut skills = Vec::new();
    let mut refused = Vec::new();
    for dir in &skill_dirs {
        let prefix = format!("{dir}/");
        let mut own = BTreeMap::new();
        for (path, bytes) in files.range(prefix.clone()..) {
            let Some(rel) = path.strip_prefix(&prefix) else {
                break;
            };
            // A file of a deeper skill belongs to that skill.
            let deeper = skill_dirs
                .iter()
                .any(|d| d != dir && d.starts_with(&prefix) && path.starts_with(&format!("{d}/")));
            if !deeper && plain(rel) {
                let key = if rel.eq_ignore_ascii_case("SKILL.md") {
                    "SKILL.md".to_string()
                } else {
                    rel.to_string()
                };
                own.insert(key, Arc::clone(bytes));
            }
        }
        match held_skill(dir, own, origin, root) {
            Ok(skill) => skills.push(skill),
            Err(reason) => refused.push(Refused {
                kind: sven_catalog::Kind::Skill,
                origin,
                path: dir.clone(),
                reason,
            }),
        }
    }
    (skills, refused)
}

/// The commands in `files`, a tree of command files by path under one
/// commands root (`review.md`, `zephyr/build.md`): each `.md` file is the
/// command of its path without the extension, held in memory.
#[must_use]
pub fn held_commands(
    files: &BTreeMap<String, Arc<[u8]>>,
    origin: SkillOrigin,
    root: &Path,
) -> (Vec<SkillInfo>, Vec<Refused>) {
    let mut commands = Vec::new();
    let mut refused = Vec::new();
    for (path, bytes) in files {
        let Some(command) = path.strip_suffix(".md").filter(|c| plain(c)) else {
            continue;
        };
        let mut refuse = |reason: String| {
            refused.push(Refused {
                kind: sven_catalog::Kind::Command,
                origin,
                path: command.to_string(),
                reason,
            });
        };
        if bytes.len() as u64 > MAX_SKILL_FILE_BYTES {
            refuse(format!("larger than {MAX_SKILL_FILE_BYTES} bytes"));
            continue;
        }
        let Ok(text) = std::str::from_utf8(bytes) else {
            refuse("not UTF-8".to_string());
            continue;
        };
        let parsed = match parse_skill_frontmatter(text) {
            Ok(p) => p,
            Err(reason) => {
                refuse(reason);
                continue;
            }
        };
        let name = parsed
            .name
            .unwrap_or_else(|| command.rsplit('/').next().unwrap_or(command).to_string());
        let file = root.join(path);
        let held: BTreeMap<String, Arc<[u8]>> =
            [("SKILL.md".to_string(), Arc::clone(bytes))].into();
        commands.push(SkillInfo {
            command: command.to_string(),
            name,
            description: parsed.description,
            version: parsed.version,
            skill_dir: file
                .parent()
                .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
            skill_md_path: file,
            content: parsed.body,
            sven_meta: parsed.sven_meta,
            origin,
            held: Some(Arc::new(HeldFiles { files: held })),
        });
    }
    (commands, refused)
}

/// A path of plain parts only: no `..`, no `.`, no empty part, not absolute.
fn plain(path: &str) -> bool {
    !path.starts_with('/')
        && path
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

fn held_skill(
    command: &str,
    files: BTreeMap<String, Arc<[u8]>>,
    origin: SkillOrigin,
    root: &Path,
) -> Result<SkillInfo, String> {
    let raw = files.get("SKILL.md").ok_or("no SKILL.md")?;
    if raw.len() as u64 > MAX_SKILL_FILE_BYTES {
        return Err(format!(
            "SKILL.md is larger than {MAX_SKILL_FILE_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(raw).map_err(|_| "SKILL.md is not UTF-8".to_string())?;
    let parsed = parse_skill_frontmatter(text)?;
    let name = parsed
        .name
        .unwrap_or_else(|| command.rsplit('/').next().unwrap_or(command).to_string());
    let skill_dir: PathBuf = root.join(command);
    Ok(SkillInfo {
        command: command.to_string(),
        name,
        description: parsed.description,
        version: parsed.version,
        skill_md_path: skill_dir.join("SKILL.md"),
        skill_dir,
        content: parsed.body,
        sven_meta: parsed.sven_meta,
        origin,
        held: Some(Arc::new(HeldFiles { files })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(entries: &[(&str, &str)]) -> BTreeMap<String, Arc<[u8]>> {
        entries
            .iter()
            .map(|(p, c)| ((*p).to_string(), Arc::from(c.as_bytes())))
            .collect()
    }

    #[test]
    fn a_held_tree_gives_skills_with_their_own_files_and_digest() {
        let files = tree(&[
            (
                "zephyr/SKILL.md",
                "---\ndescription: Zephyr work\n---\nBody",
            ),
            ("zephyr/references/west.md", "west"),
            (
                "zephyr/build/SKILL.md",
                "---\ndescription: Build\n---\nBuild body",
            ),
            ("zephyr/build/notes.md", "notes"),
        ]);
        let (skills, refused) = held_skills(&files, SkillOrigin::Builtin, Path::new("builtin:"));
        assert!(refused.is_empty());
        let zephyr = skills.iter().find(|s| s.command == "zephyr").unwrap();
        assert_eq!(
            zephyr.held.as_ref().unwrap().bundled(),
            ["references/west.md"]
        );
        assert_eq!(zephyr.read_held("references/west.md"), Some(&b"west"[..]));
        assert_eq!(zephyr.read_held("../build/notes.md"), None);
        assert_eq!(zephyr.read_held("build/notes.md"), None);
        let loaded = zephyr.load().unwrap();
        assert_eq!(loaded.body, "Body");
        assert_eq!(loaded.skill_md_sha256.len(), 64);
        let build = skills.iter().find(|s| s.command == "zephyr/build").unwrap();
        assert_eq!(build.held.as_ref().unwrap().bundled(), ["notes.md"]);
    }

    #[test]
    fn a_bad_skill_is_refused_with_its_reason_and_paths_cannot_escape() {
        let files = tree(&[
            ("bad/SKILL.md", "---\nname: x\n---\nno description"),
            ("../evil/SKILL.md", "---\ndescription: d\n---\n"),
        ]);
        let (skills, refused) = held_skills(&files, SkillOrigin::Package, Path::new("loop:"));
        assert!(skills.is_empty());
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].path, "bad");
    }
}
