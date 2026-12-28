// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent platforms that offer only what each
// computer can really run, for its clients. If your team needs expertise in
// agent runtimes and their packaging then you can procure our services by
// sending an email to info@swedishembedded.com.

//! How a session finds its definitions and what it can run: one discovery
//! with the built-in content (SL-SPEC-011 DSC-1, BLT-1), and the facts the
//! catalog resolves against.

use std::path::Path;
use std::sync::OnceLock;

use sven_workspace::{BuiltinContent, Definitions, Roots};

/// The content carried in this binary, read once.
#[must_use]
pub fn builtin_content() -> &'static BuiltinContent {
    static CONTENT: OnceLock<BuiltinContent> = OnceLock::new();
    CONTENT.get_or_init(|| BuiltinContent::from_static(sven_content::FILES))
}

/// The definitions of a session at `project_root`: the built-ins, the system
/// roots, the person's home and the project. `workspace_children` also reads
/// the repositories directly under the project root, as a cloud workspace
/// root holds them (DSC-5); a host turns it on.
#[must_use]
pub fn discover(project_root: Option<&Path>, workspace_children: bool) -> Definitions {
    let home = sven_roots::home_dir();
    sven_workspace::discover_definitions(&Roots {
        project_root,
        home: home.as_deref(),
        include_system: true,
        workspace_children,
        builtin: Some(builtin_content()),
    })
}

/// The catalog's name for a kind of effect.
#[must_use]
pub fn effect_name(capability: sven_hsm::ToolCapability) -> &'static str {
    use sven_hsm::ToolCapability as C;
    match capability {
        C::ReadFile => "read_file",
        C::WriteFile => "write_file",
        C::DeleteFile => "delete_file",
        C::ExecuteShell => "execute_shell",
        C::NetworkAccess => "network_access",
        C::GitOperation => "git_operation",
        C::RunVerifier => "run_verifier",
        C::ControlDevice => "control_device",
        C::SpawnChild => "spawn_child",
    }
}

/// Keeps in `skills` only those the session can run with the tools of
/// `registry`: their kinds of effect, tools, programs and variables
/// (SL-SPEC-011 P-03, G-10). A hosted session, whose tools have no shell,
/// then never lists a skill that needs one. The catalog decides, as it does
/// for every other list.
pub fn retain_runnable_skills(
    skills: &sven_workspace::SharedSkills,
    registry: &sven_tool_registry::ToolRegistry,
) {
    let names = registry.names();
    let found = Definitions {
        skills: skills.get().to_vec(),
        ..Definitions::default()
    };
    let mut facts = found.probe_facts(&[]);
    facts.effects = names
        .iter()
        .map(|n| effect_name(registry.capability_of(n)).to_string())
        .collect();
    facts.tools = names.into_iter().collect();
    let generation = sven_catalog::resolve(found.candidates(), &facts, 0);
    let kept: Vec<_> = found
        .skills
        .into_iter()
        .filter(|skill| {
            generation
                .entries
                .iter()
                .find(|e| {
                    e.kind == sven_catalog::Kind::Skill
                        && e.origin == skill.origin.catalog()
                        && e.path == skill.command
                })
                .is_some_and(|e| e.readiness.can_run())
        })
        .collect();
    skills.set(kept);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    #[test]
    fn a_session_keeps_only_the_skills_its_tools_can_run() {
        let files: BTreeMap<String, Arc<[u8]>> = [
            (
                "build/SKILL.md",
                "---\ndescription: Build\nsven:\n  needs:\n    effects: [execute_shell]\n---\nB",
            ),
            ("notes/SKILL.md", "---\ndescription: Notes\n---\nN"),
        ]
        .into_iter()
        .map(|(p, c)| (p.to_string(), Arc::from(c.as_bytes())))
        .collect();
        let (held, _) = sven_workspace::held_skills(
            &files,
            sven_workspace::SkillOrigin::Builtin,
            Path::new("builtin:"),
        );
        let skills = sven_workspace::SharedSkills::new(held);
        retain_runnable_skills(&skills, &sven_tool_registry::ToolRegistry::new());
        let kept: Vec<_> = skills.get().iter().map(|s| s.command.clone()).collect();
        assert_eq!(kept, ["notes"]);
    }
}
