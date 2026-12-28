// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for getting AI agents to the
// right instructions in one step for its clients. If your team needs
// expertise in agent skills and tool naming then you can procure our services
// by sending an email to info@swedishembedded.com.
//! The skill a name a model wrote means.
//!
//! A skill an app serves is named `<app>_<account>__<skill>`, while that
//! app's tools are named `<server>-<app>_<account>__<tool>`. A model that has
//! seen both writes either form for either kind, or just the last part. A
//! name resolves when it is a command exactly, or when one command, and only
//! one, is what it says with the server prefix dropped or with the account
//! prefix left out. Two candidates resolve to none: guessing between two
//! skills would load the wrong instructions silently.

use crate::SkillInfo;

/// The command of the one skill in `skills` that `name` means, if exactly
/// one does.
#[must_use]
pub fn resolve_skill_command(skills: &[SkillInfo], name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(exact) = skills.iter().find(|s| s.command == name) {
        return Some(exact.command.clone());
    }
    // `connectors-kb_kb__x` names the skill `kb_kb__x`: the part
    // before the first `-` is a server's, when an account prefix follows.
    if let Some((_, rest)) = name.split_once('-') {
        if rest.contains("__") {
            if let Some(found) = skills.iter().find(|s| s.command == rest) {
                return Some(found.command.clone());
            }
        }
    }
    // `x` (or `<anything>__x`) names the one skill whose own part is `x`.
    let own = name.rsplit("__").next().unwrap_or(name);
    let mut matching = skills
        .iter()
        .filter(|s| s.command.rsplit("__").next() == Some(own));
    match (matching.next(), matching.next()) {
        (Some(only), None) => Some(only.command.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(command: &str) -> SkillInfo {
        SkillInfo {
            command: command.to_string(),
            name: command.to_string(),
            description: String::new(),
            version: None,
            skill_md_path: std::path::PathBuf::new(),
            skill_dir: std::path::PathBuf::new(),
            content: String::new(),
            sven_meta: None,
            origin: crate::SkillOrigin::Project,
            held: None,
        }
    }

    fn skills() -> Vec<SkillInfo> {
        vec![
            skill("notes_main__file-note"),
            skill("notes_main__find-notes"),
            skill("github_work__review"),
            skill("github_home__review"),
            skill("sven/plan"),
        ]
    }

    #[test]
    fn every_form_a_model_writes_for_one_skill_resolves_to_its_command() {
        let skills = skills();
        for written in [
            "notes_main__file-note",
            "connectors-notes_main__file-note",
            "file-note",
            " file-note ",
        ] {
            assert_eq!(
                resolve_skill_command(&skills, written).as_deref(),
                Some("notes_main__file-note"),
                "{written}"
            );
        }
        assert_eq!(
            resolve_skill_command(&skills, "sven/plan").as_deref(),
            Some("sven/plan")
        );
    }

    #[test]
    fn a_name_two_skills_could_mean_or_none_does_resolves_to_nothing() {
        let skills = skills();
        assert_eq!(resolve_skill_command(&skills, "review"), None);
        assert_eq!(
            resolve_skill_command(&skills, "connectors-other__review"),
            None
        );
        assert_eq!(resolve_skill_command(&skills, "nothing"), None);
        assert_eq!(resolve_skill_command(&skills, ""), None);
        assert_eq!(
            resolve_skill_command(&skills, "github_work__review").as_deref(),
            Some("github_work__review"),
            "the exact command always wins"
        );
    }
}
