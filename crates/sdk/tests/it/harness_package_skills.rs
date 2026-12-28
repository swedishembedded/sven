// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec (SL-SPEC-011 section 13.4): a loop package's own skills are held in
//! memory for the run that executes it. Its agents load them; nothing is
//! written to the workspace; a chat session in the same workspace cannot
//! load them; and inside the run a package skill wins over a workspace skill
//! of the same name, which stays unchanged.
//!
//! Swedish Embedded AB implements agent workflows that run exactly the
//! instructions they were packaged with, for its clients. If your team needs
//! expertise in reproducible agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use sven_harness_spec::resources::Resource;
use sven_harness_spec::HarnessBundle;
use sven_model::ResponseEvent;
use sven_model_mock::ScriptedMockProvider;
use sven_sdk::{Engine, RunOptions, Toolset};

const DOCUMENT: &str = r#"
api_version: "2"
name: packaged
execution: { limits: { model_turns: 10 } }
capabilities: [ReadFile]
workflow:
  - name: use-skill
    task: "Load the skill and follow it."
"#;

fn load_then_answer() -> Arc<ScriptedMockProvider> {
    Arc::new(ScriptedMockProvider::new(vec![
        vec![
            ResponseEvent::ToolCall {
                index: 0,
                id: "l1".into(),
                name: "skill".into(),
                arguments: json!({"action": "load", "name": "triage"}).to_string(),
            },
            ResponseEvent::Done,
        ],
        vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done],
    ]))
}

fn bundle() -> String {
    let skill = "---\ndescription: Triage a failure\n---\nTHE LOOP'S OWN TRIAGE TEXT";
    let bundle = HarnessBundle {
        document: DOCUMENT.to_string(),
        resources: BTreeMap::from([(
            "skills/triage/SKILL.md".to_string(),
            Resource {
                content: skill.as_bytes().to_vec(),
                executable: false,
            },
        )]),
        ..Default::default()
    };
    serde_yaml::to_string(&bundle).expect("serializes")
}

fn last_request_text(model: &ScriptedMockProvider) -> String {
    let request = model
        .last_request
        .lock()
        .unwrap()
        .clone()
        .expect("a request");
    format!("{:?}", request.messages)
}

#[tokio::test]
async fn a_runs_agents_load_its_package_skill_and_the_workspace_is_untouched() {
    let project = tempfile::tempdir().expect("a project");
    let own = project.path().join(".sven/skills/triage/SKILL.md");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    std::fs::write(&own, "---\ndescription: Mine\n---\nTHE PERSON'S OWN TEXT").unwrap();

    let model = load_then_answer();
    let engine = Engine::builder()
        .model_provider(model.clone())
        .project_root(project.path())
        .toolset(Toolset::research())
        .build()
        .expect("an engine builds");
    let harness = engine.load_harness_from_str(&bundle()).expect("loads");
    let mut run = harness.start(json!({})).expect("starts");
    let outcome = tokio::time::timeout(Duration::from_secs(30), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    let seen = last_request_text(&model);
    assert!(seen.contains("THE LOOP'S OWN TRIAGE TEXT"), "{seen}");
    assert!(!seen.contains("THE PERSON'S OWN TEXT"), "{seen}");
    // Nothing of the package reached the workspace's skill roots.
    assert!(!project.path().join(".agents").exists());
    assert_eq!(
        std::fs::read_to_string(&own).unwrap(),
        "---\ndescription: Mine\n---\nTHE PERSON'S OWN TEXT"
    );

    // A chat session in the same workspace gets the person's own skill.
    let chat_model = load_then_answer();
    let chat = Engine::builder()
        .model_provider(chat_model.clone())
        .project_root(project.path())
        .toolset(Toolset::research())
        .build()
        .expect("an engine builds");
    let mut agent = chat.agent("agent");
    tokio::time::timeout(Duration::from_secs(20), agent.send("go"))
        .await
        .expect("the turn ends")
        .expect("an outcome");
    let seen = last_request_text(&chat_model);
    assert!(seen.contains("THE PERSON'S OWN TEXT"), "{seen}");
    assert!(!seen.contains("THE LOOP'S OWN TRIAGE TEXT"), "{seen}");
}
