// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms that offer only what each
// computer can really run, for its clients. If your team needs expertise in
// agent runtimes and their packaging then you can procure our services by
// sending an email to info@swedishembedded.com.

//! One discovery of every definition a session can know: skills, agents and
//! commands, from the roots the caller names (SL-SPEC-011 DSC-1), with each
//! refused definition and its reason (DSC-2), and their catalog candidates.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use sven_catalog::{Candidate, Kind, References};

use crate::agents::{discover_agents_anchored, held_agents, AgentInfo};
use crate::commands::{discover_commands_anchored, load_command_file};
pub use crate::refused::Refused;
use crate::skill_held::{held_commands, held_skills};
use crate::skill_origin::{SkillOrigin, CONFIG_DIRS};
use crate::skills::{
    discover_skills_refusing, enumerate_md_files_recursive, scan_skills_dir_refusing, SkillInfo,
};

/// Definitions carried in the binary, by path under their root:
/// `skills/zephyr/SKILL.md`, `agents/reviewer.md`, `commands/review.md`.
#[derive(Debug, Default, Clone)]
pub struct BuiltinContent {
    pub files: BTreeMap<String, Arc<[u8]>>,
}

impl BuiltinContent {
    /// From `(path, bytes)` pairs, as an embedded table gives them.
    #[must_use]
    pub fn from_static(files: &[(&str, &'static [u8])]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(p, b)| ((*p).to_string(), Arc::from(*b)))
                .collect(),
        }
    }

    fn under(&self, kind: &str) -> BTreeMap<String, Arc<[u8]>> {
        let prefix = format!("{kind}/");
        self.files
            .iter()
            .filter_map(|(p, b)| Some((p.strip_prefix(&prefix)?.to_string(), Arc::clone(b))))
            .collect()
    }
}

/// Every root one discovery reads. Nothing outside these is read: no real
/// home directory, no working directory (DSC-1, R-03).
#[derive(Debug, Default, Clone, Copy)]
pub struct Roots<'a> {
    pub project_root: Option<&'a Path>,
    pub home: Option<&'a Path>,
    /// Read `/usr/share/sven/...` and `/usr/local/share/sven/...`.
    pub include_system: bool,
    /// Also read the configuration directories of each directory directly
    /// under the project root, as a cloud workspace holds repositories
    /// under `/workspace` (DSC-5). Their paths start with the directory's
    /// name.
    pub workspace_children: bool,
    /// The built-in content, lowest precedence.
    pub builtin: Option<&'a BuiltinContent>,
}

/// What one discovery found.
#[derive(Debug, Default, Clone)]
pub struct Definitions {
    pub skills: Vec<SkillInfo>,
    pub agents: Vec<AgentInfo>,
    /// Commands of every origin. Two origins can hold the same path; the
    /// catalog names them apart.
    pub commands: Vec<SkillInfo>,
    /// Loops of every origin found (SL-SPEC-011 LOP-1).
    pub loops: Vec<crate::loops::LoopInfo>,
    pub refused: Vec<Refused>,
}

impl Definitions {
    /// The facts of a session on this computer: `effects` as the session
    /// allows them, and the programs and variables the definitions need,
    /// probed here (an executable file on the path; a variable set and not
    /// empty). Nothing a definition names is run.
    #[must_use]
    pub fn probe_facts(&self, effects: &[&str]) -> sven_catalog::Facts {
        let mut bins = std::collections::BTreeSet::new();
        let mut env = std::collections::BTreeSet::new();
        for c in self.candidates() {
            for bin in c.needs.bins {
                if crate::skills::which_available(&bin) {
                    bins.insert(bin);
                }
            }
            for var in c.needs.env {
                if crate::skills::env_vars_set(std::slice::from_ref(&var)) {
                    env.insert(var);
                }
            }
        }
        sven_catalog::Facts {
            effects: effects.iter().map(|e| (*e).to_string()).collect(),
            bins,
            env,
            ..sven_catalog::Facts::default()
        }
    }

    /// The catalog candidates of everything found and refused.
    #[must_use]
    pub fn candidates(&self) -> Vec<Candidate> {
        let mut out: Vec<Candidate> = Vec::new();
        out.extend(self.commands.iter().map(command_candidate));
        out.extend(self.skills.iter().map(skill_candidate));
        out.extend(self.agents.iter().map(agent_candidate));
        out.extend(self.loops.iter().map(crate::loops::loop_candidate));
        out.extend(self.refused.iter().map(Refused::candidate));
        out
    }
}

/// Discover every definition under `roots`.
#[must_use]
pub fn discover_definitions(roots: &Roots<'_>) -> Definitions {
    let mut refused = Vec::new();
    let builtin_root = PathBuf::from("builtin:");

    // Skills: built-ins lowest, then system, ancestors, home and project,
    // keyed by command so a narrower place wins.
    let mut skills: BTreeMap<String, SkillInfo> = BTreeMap::new();
    let mut agents: BTreeMap<String, AgentInfo> = BTreeMap::new();
    let mut commands: Vec<SkillInfo> = Vec::new();
    let mut loops: BTreeMap<String, crate::loops::LoopInfo> = BTreeMap::new();
    if let Some(builtin) = roots.builtin {
        let (found, refusals) = crate::loops::held_loops(&builtin.under("loops"));
        refused.extend(refusals);
        loops.extend(found.into_iter().map(|l| (l.name.clone(), l)));
        let (found, refusals) = held_skills(
            &builtin.under("skills"),
            SkillOrigin::Builtin,
            &builtin_root,
        );
        refused.extend(refusals);
        skills.extend(found.into_iter().map(|s| (s.command.clone(), s)));
        let (found, refusals) = held_agents(&builtin.under("agents"), &builtin_root.join("agents"));
        refused.extend(refusals);
        agents.extend(found.into_iter().map(|a| (a.name.clone(), a)));
        let (found, refusals) = held_commands(
            &builtin.under("commands"),
            SkillOrigin::Builtin,
            &builtin_root.join("commands"),
        );
        refused.extend(refusals);
        commands.extend(found);
    }
    for skill in discover_skills_refusing(
        roots.project_root,
        roots.home,
        roots.include_system,
        None,
        &mut refused,
    ) {
        skills.insert(skill.command.clone(), skill);
    }
    for agent in discover_agents_anchored(roots.project_root, roots.home, roots.include_system) {
        agents.insert(agent.name.clone(), agent);
    }
    for found in crate::loops::discover_loops_anchored(
        roots.project_root,
        roots.home,
        roots.include_system,
        &mut refused,
    ) {
        loops.insert(found.name.clone(), found);
    }
    commands.extend(discover_commands_anchored(
        roots.project_root,
        roots.home,
        roots.include_system,
    ));

    if roots.workspace_children {
        if let Some(root) = roots.project_root {
            for (child, name) in children(root) {
                for config in CONFIG_DIRS {
                    let dir = child.join(config);
                    let source = dir.to_string_lossy().into_owned();
                    for mut skill in scan_skills_dir_refusing(
                        &dir.join("skills"),
                        &source,
                        SkillOrigin::Ancestor,
                        &mut refused,
                    ) {
                        skill.command = format!("{name}/{}", skill.command);
                        skills.insert(skill.command.clone(), skill);
                    }
                    for mut cmd in workspace_commands(&dir.join("commands")) {
                        cmd.command = format!("{name}/{}", cmd.command);
                        commands.push(cmd);
                    }
                }
            }
        }
    }

    Definitions {
        skills: skills.into_values().collect(),
        agents: agents.into_values().collect(),
        commands,
        loops: loops.into_values().collect(),
        refused,
    }
}

/// The directories directly under `root` that are not hidden.
fn children(root: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out: Vec<(PathBuf, String)> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            (!name.starts_with('.')).then(|| (e.path(), name))
        })
        .collect();
    out.sort();
    out
}

fn workspace_commands(dir: &Path) -> Vec<SkillInfo> {
    enumerate_md_files_recursive(dir, dir)
        .into_iter()
        .filter_map(|(key, path)| load_command_file(&path, &key, SkillOrigin::Ancestor))
        .collect()
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    format!("{:x}", hash.finalize())
}

/// A skill as a catalog candidate.
#[must_use]
pub fn skill_candidate(skill: &SkillInfo) -> Candidate {
    let meta = skill.sven_meta.clone().unwrap_or_default();
    Candidate {
        kind: Kind::Skill,
        origin: skill.origin.catalog(),
        path: skill.command.clone(),
        namespace: None,
        name: skill.name.clone(),
        description: skill.description.clone(),
        outcome: meta.outcome.clone(),
        revision: digest(&[&skill.description, &skill.content]),
        needs: meta.all_needs(),
        references: References::default(),
        arguments: Vec::new(),
        runs_remotely: true,
        depth: skill.skill_dir.components().count(),
        refusals: Vec::new(),
        relevant: false,
    }
}

/// An agent as a catalog candidate. Its skills are its references.
#[must_use]
pub fn agent_candidate(agent: &AgentInfo) -> Candidate {
    Candidate {
        kind: Kind::Agent,
        origin: agent.origin.catalog(),
        path: agent.name.clone(),
        namespace: None,
        name: agent.name.clone(),
        description: agent.description.clone(),
        outcome: agent.outcome.clone(),
        revision: digest(&[&agent.description, &agent.content]),
        needs: agent.needs.clone(),
        references: References {
            skills: agent.skills.clone(),
            ..References::default()
        },
        arguments: Vec::new(),
        runs_remotely: true,
        depth: agent.agent_md_path.components().count(),
        refusals: Vec::new(),
        relevant: false,
    }
}

/// A command file as a catalog candidate.
#[must_use]
pub fn command_candidate(command: &SkillInfo) -> Candidate {
    let meta = command.sven_meta.clone().unwrap_or_default();
    Candidate {
        kind: Kind::Command,
        origin: command.origin.catalog(),
        path: command.command.clone(),
        namespace: None,
        name: command.name.clone(),
        description: command.description.clone(),
        outcome: meta.outcome.clone(),
        revision: digest(&[&command.description, &command.content]),
        needs: meta.all_needs(),
        references: meta.references.clone().unwrap_or_default(),
        arguments: meta.arguments.clone(),
        runs_remotely: true,
        depth: command.skill_md_path.components().count(),
        refusals: Vec::new(),
        relevant: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn one_discovery_finds_every_kind_and_records_what_it_refused() {
        let tmp = TempDir::new().unwrap();
        let project = tmp.path().join("p");
        write(
            &project.join(".sven/skills/review/SKILL.md"),
            "---\ndescription: Review\n---\nbody",
        );
        write(
            &project.join(".agents/skills/needs-tool/SKILL.md"),
            "---\ndescription: d\nsven:\n  requires_bins: [no-such-program-xyz]\n---\n",
        );
        write(
            &project.join(".sven/agents/reviewer.md"),
            "---\ndescription: Reviews\nreadonly: true\nskills: [review]\n---\nYou review.",
        );
        write(
            &project.join(".sven/commands/check.md"),
            "---\ndescription: Check\nsven:\n  references:\n    skills: [review]\n---\nCheck it.",
        );
        let builtin = BuiltinContent::from_static(&[
            (
                "commands/review.md",
                b"---\ndescription: Built-in review\n---\nReview.",
            ),
            (
                "skills/zephyr/SKILL.md",
                b"---\ndescription: Zephyr\n---\nZ",
            ),
        ]);
        let found = discover_definitions(&Roots {
            project_root: Some(&project),
            home: None,
            include_system: false,
            workspace_children: false,
            builtin: Some(&builtin),
        });
        let skills: Vec<_> = found
            .skills
            .iter()
            .map(|s| (s.command.as_str(), s.origin))
            .collect();
        assert!(skills.contains(&("review", SkillOrigin::Project)));
        assert!(skills.contains(&("zephyr", SkillOrigin::Builtin)));
        assert_eq!(found.agents[0].origin, SkillOrigin::Project);
        assert_eq!(found.agents[0].skills, ["review"]);
        assert_eq!(found.commands.len(), 2);
        assert_eq!(found.refused.len(), 1);
        assert!(found.refused[0].reason.contains("no-such-program-xyz"));

        let generation =
            sven_catalog::resolve(found.candidates(), &sven_catalog::Facts::default(), 1);
        let check = generation.find(Kind::Command, "check").unwrap();
        assert!(check.readiness.can_run(), "{:?}", check.readiness);
        assert!(generation.find(Kind::Command, "sven:review").is_some());
    }

    #[test]
    fn a_cloud_workspace_root_also_finds_its_repositories_definitions() {
        let tmp = TempDir::new().unwrap();
        let workspace = tmp.path().join("workspace");
        write(
            &workspace.join("repo/.agents/commands/release/check.md"),
            "---\ndescription: Release check\n---\nCheck.",
        );
        write(
            &workspace.join("repo/.agents/skills/build/SKILL.md"),
            "---\ndescription: Build\n---\nB",
        );
        let roots = Roots {
            project_root: Some(&workspace),
            workspace_children: true,
            ..Roots::default()
        };
        let found = discover_definitions(&roots);
        assert_eq!(found.commands[0].command, "repo/release/check");
        assert_eq!(found.skills[0].command, "repo/build");
        let without = discover_definitions(&Roots {
            workspace_children: false,
            ..roots
        });
        assert!(without.commands.is_empty());
    }
}
