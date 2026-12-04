// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: loading a skill is part of the configuration a run succeeded or
//! failed under, so the exported trajectory records it. The step that made
//! the `skill` call carries `extra.sven.skill` naming the skill's command,
//! its declared version, the kind of place it was found in and the SHA-256 of the exact `SKILL.md` bytes that
//! were loaded, so a later run can be pinned to the same revision and a
//! changed skill is told apart from the one that was measured.
//!
//! Swedish Embedded AB implements reproducible agent runtimes for its clients.
//! If your team needs expertise in measuring which instructions an agent ran
//! under then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use sha2::{Digest, Sha256};
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::atif::{validate_trajectory, SkillOrigin, SkillRecord};
use sven_sdk::{Engine, Toolset};

const SKILL_MD: &str = "---\n\
description: Find the root cause of a failure before changing code.\n\
version: 1.2.0\n\
---\n\
\n\
Reproduce the failure, then bisect.\n";

fn load(id: &str, name: &str) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: id.into(),
            name: "skill".into(),
            arguments: format!(r#"{{"action":"load","name":"{name}"}}"#),
        },
        ResponseEvent::Done,
    ]
}

#[tokio::test]
async fn a_loaded_skill_is_recorded_with_its_revision() {
    let root = tempfile::tempdir().expect("a project directory");
    let skill_dir = root.path().join(".sven/skills/engineering/debug");
    std::fs::create_dir_all(&skill_dir).expect("the skill directory");
    std::fs::write(skill_dir.join("SKILL.md"), SKILL_MD).expect("the skill");

    let scripts = vec![
        load("s1", "engineering/debug"),
        // A skill that does not exist was not loaded and is not recorded.
        load("s2", "engineering/missing"),
        vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done],
    ];
    let engine = Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::new(scripts)))
        .project_root(root.path())
        .toolset(Toolset::research())
        .build()
        .expect("an engine builds");

    let mut agent = engine.agent("agent");
    tokio::time::timeout(std::time::Duration::from_secs(20), agent.send("go"))
        .await
        .expect("the run ends")
        .expect("an outcome");

    let trajectory = agent.trajectory();
    assert_eq!(validate_trajectory(&trajectory), Ok(()));
    let loads: Vec<_> = trajectory
        .steps
        .iter()
        .filter_map(|s| SkillRecord::from_extra(s.extra.as_ref()?))
        .flat_map(|record| record.loads)
        .collect();
    assert_eq!(loads.len(), 1, "only the skill that loaded: {loads:?}");
    let load = &loads[0];
    assert_eq!(load.call_id, "s1", "the executor names the call");
    assert_eq!(load.command, "engineering/debug");
    assert_eq!(load.version.as_deref(), Some("1.2.0"));
    assert_eq!(load.origin, SkillOrigin::Project, "found in the project");
    let expected = format!("{:x}", Sha256::digest(SKILL_MD.as_bytes()));
    assert_eq!(load.skill_md_sha256, expected, "the bytes that were loaded");
}
