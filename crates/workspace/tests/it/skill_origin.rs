// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: every discovered skill says where it was found, so a host can decide
//! which kinds of skill a session may use and a trajectory can say which kind
//! the model was given. A skill in the project's own skill roots is
//! `Project`, one in the home directory's is `Home`, one in any directory
//! above either is `Ancestor`, and one a host adds is `Served`. Precedence is
//! unchanged: the origin is that of the copy that won.
//!
//! Swedish Embedded AB implements agent runtimes that know where their
//! instructions came from, for its clients. If your team needs expertise in
//! controlling what an agent is told then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::Path;

use sven_workspace::{
    add_served_skills, discover_skills_anchored, SharedSkills, SkillInfo, SkillOrigin,
};

fn skill(root: &Path, command: &str) {
    let dir = root.join(command);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\ndescription: {command} skill.\n---\nBody.\n"),
    )
    .unwrap();
}

fn origin_of(skills: &[SkillInfo], command: &str) -> SkillOrigin {
    skills
        .iter()
        .find(|s| s.command == command)
        .unwrap_or_else(|| panic!("{command} is discovered"))
        .origin
}

#[test]
fn every_discovered_skill_names_the_kind_of_place_it_came_from() {
    let top = tempfile::tempdir().unwrap();
    let home = top.path().join("home");
    let project = top.path().join("work/project");
    skill(&top.path().join(".sven/skills"), "above");
    skill(&home.join(".sven/skills"), "mine");
    skill(&project.join(".claude/skills"), "ours");
    // The project's copy wins over the home directory's, and says so.
    skill(&home.join(".sven/skills"), "shared");
    skill(&project.join(".sven/skills"), "shared");

    let skills = discover_skills_anchored(Some(&project), Some(&home), false);
    assert_eq!(origin_of(&skills, "above"), SkillOrigin::Ancestor);
    assert_eq!(origin_of(&skills, "mine"), SkillOrigin::Home);
    assert_eq!(origin_of(&skills, "ours"), SkillOrigin::Project);
    assert_eq!(origin_of(&skills, "shared"), SkillOrigin::Project);

    let served = tempfile::tempdir().unwrap();
    skill(served.path(), "case-manager");
    let shared = SharedSkills::new(skills);
    add_served_skills(&shared, served.path(), "served");
    assert_eq!(
        origin_of(&shared.get(), "case-manager"),
        SkillOrigin::Served
    );
}
