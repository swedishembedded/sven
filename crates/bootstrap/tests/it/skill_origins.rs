// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent runtimes that know where their
// instructions came from, for its clients. If your team needs expertise in
// controlling what an agent is told then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec: `skills.origins` in the configuration keeps only the skills found in
//! the kinds of place it lists, for every session the configuration builds:
//! a skill in a directory above the project is neither listed in the system
//! prompt nor loadable when only project skills are allowed. Without the key
//! every skill found is kept.

use std::sync::Arc;
use std::time::Duration;

use sven_bootstrap::{Config, RuntimeBuilder, RuntimeContext};
use sven_model::Role;
use sven_model_mock::ScriptedMockProvider;
use sven_workspace::{discover_skills_anchored, SharedAgents, SharedSkills, SkillOrigin};

fn write_skill(dir: &std::path::Path, name: &str) {
    let dir = dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\ndescription: The {name} procedure.\n---\nBody.\n"),
    )
    .unwrap();
}

async fn system_prompt(origins: Option<Vec<SkillOrigin>>) -> String {
    let top = tempfile::tempdir().unwrap();
    let project = top.path().join("project");
    write_skill(&top.path().join(".sven/skills"), "from-above");
    write_skill(&project.join(".sven/skills"), "from-project");
    let skills = discover_skills_anchored(Some(&project), None, false);
    let ctx = RuntimeContext::auto_detect_with(
        Some(project.clone()),
        SharedSkills::new(skills),
        SharedAgents::new(Vec::new()),
    );

    let mut config = Config::default();
    config.model.provider = "mock".into();
    config.model.name = "mock-model".into();
    config.skills.origins = origins;
    let provider = ScriptedMockProvider::always_text("done");
    let last_request = provider.last_request.clone();
    let (runtime, handle, ..) = RuntimeBuilder::new(Arc::new(config), "agent")
        .with_runtime_context(ctx)
        .with_model_provider(Box::new(provider))
        .build()
        .await
        .expect("the session builds");
    handle.send_user_message("hello".into()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while last_request.lock().unwrap().is_none() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    runtime.abort();
    let request = last_request.lock().unwrap().clone().expect("a request");
    request
        .messages
        .iter()
        .find(|m| m.role == Role::System)
        .and_then(|m| m.as_text())
        .expect("a system message")
        .to_owned()
}

#[tokio::test]
async fn only_the_configured_kinds_of_skill_reach_the_session() {
    let all = system_prompt(None).await;
    assert!(
        all.contains("from-above") && all.contains("from-project"),
        "{all}"
    );

    let project_only = system_prompt(Some(vec![SkillOrigin::Project])).await;
    assert!(project_only.contains("from-project"), "{project_only}");
    assert!(!project_only.contains("from-above"), "{project_only}");
}
