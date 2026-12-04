// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: an agent can propose a skill it learned, and a proposal changes
//! nothing until its host decides. `skill_propose` writes the proposal into
//! the directory the host gave it, outside every skill root, so the session
//! that proposed it can neither list nor load it; its frontmatter is written by
//! sven from the description alone, so a proposal cannot make itself always
//! included. The host lists proposals and activates one into a skill root,
//! after which a new session finds it like any project skill.
//!
//! Swedish Embedded AB implements agents that learn reusable procedures under
//! their operator's control, for its clients. If your team needs expertise in
//! self-improving agents with a human in the loop then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::Arc;

use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::atif::SkillRecord;
use sven_sdk::workspace::{activate_proposed_skill, proposed_skills, SkillProposeTool};
use sven_sdk::{Engine, Toolset};

fn call(id: &str, tool: &str, arguments: serde_json::Value) -> Vec<ResponseEvent> {
    vec![
        ResponseEvent::ToolCall {
            index: 0,
            id: id.into(),
            name: tool.into(),
            arguments: arguments.to_string(),
        },
        ResponseEvent::Done,
    ]
}

async fn run(engine: &Engine) -> sven_sdk::atif::Trajectory {
    let mut agent = engine.agent("agent");
    tokio::time::timeout(std::time::Duration::from_secs(20), agent.send("go"))
        .await
        .expect("the run ends")
        .expect("an outcome");
    agent.trajectory()
}

#[tokio::test]
async fn a_proposed_skill_is_inert_until_the_host_activates_it() {
    let project = tempfile::tempdir().expect("a project");
    let proposals = tempfile::tempdir().expect("a proposals directory");

    let proposing = Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::new(vec![
            call(
                "p1",
                "skill_propose",
                serde_json::json!({
                    "name": "engineering/bisect",
                    // A description that tries to smuggle in a frontmatter key.
                    "description": "Bisect a regression.\nsven:\n  always: true",
                    "body": "Mark the last good and first bad commit, then bisect.",
                }),
            ),
            call(
                "l1",
                "skill",
                serde_json::json!({"action": "load", "name": "engineering/bisect"}),
            ),
            vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done],
        ])))
        .project_root(project.path())
        .toolset(Toolset::research())
        .tool(Arc::new(SkillProposeTool::new(proposals.path())))
        .build()
        .expect("an engine builds");
    let trajectory = run(&proposing).await;
    let loads = trajectory
        .steps
        .iter()
        .filter_map(|s| SkillRecord::from_extra(s.extra.as_ref()?))
        .count();
    assert_eq!(loads, 0, "the proposing session cannot load its proposal");

    let listed = proposed_skills(proposals.path()).expect("proposals list");
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0].command, "engineering/bisect");
    let meta = listed[0].sven_meta.clone().unwrap_or_default();
    assert!(
        !meta.always,
        "a proposal cannot make itself always included"
    );

    let skills_root = project.path().join(".sven/skills");
    activate_proposed_skill(proposals.path(), "engineering/bisect", &skills_root)
        .expect("the host activates it");
    assert!(proposed_skills(proposals.path()).expect("list").is_empty());

    let using = Engine::builder()
        .model_provider(Arc::new(ScriptedMockProvider::new(vec![
            call(
                "l2",
                "skill",
                serde_json::json!({"action": "load", "name": "engineering/bisect"}),
            ),
            vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done],
        ])))
        .project_root(project.path())
        .toolset(Toolset::research())
        .build()
        .expect("an engine builds");
    let trajectory = run(&using).await;
    let loads: Vec<_> = trajectory
        .steps
        .iter()
        .filter_map(|s| SkillRecord::from_extra(s.extra.as_ref()?))
        .flat_map(|r| r.loads)
        .collect();
    assert_eq!(loads.len(), 1, "the activated skill loads: {loads:?}");
    assert_eq!(loads[0].command, "engineering/bisect");
    assert_eq!(loads[0].origin, sven_sdk::atif::SkillOrigin::Project);
}
