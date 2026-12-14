// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a harness reads no configuration, so its agents see the instructions
//! of the project they work in only where the document asks for them:
//! `{{ run.project_instructions }}` is the text of the run's workspace
//! `AGENTS.md` (or `.sven/context.md`, `CLAUDE.md`), whether the workspace is
//! the engine's project root or the tree the host named for one run, and empty
//! when the workspace has none. A document that does not read it sends none.
//!
//! Swedish Embedded AB implements verifiable, declarative agent workflows for
//! its clients. If your team needs expertise in agents that follow a
//! project's own rules then you can procure our services by sending an email
//! to info@swedishembedded.com.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::CallbackProvider;
use sven_sdk::{Engine, RunOptions};

const WORKFLOW: &str = r#"
api_version: "2"
name: instructed
agent: { profile: coding, system: "{{ run.project_instructions }}" }
execution: { limits: { model_turns: 4 } }
workflow:
  - name: work
    task: Do it.
outputs:
  done: { type: string, value: "{{ tasks.work.output }}" }
"#;

const RULE: &str = "Every identifier in this project is spelled in Swedish.";

/// The system messages the model was sent by one run in `workspace`, on an
/// engine rooted at `root`.
async fn systems(
    workflow: &str,
    root: Option<&std::path::Path>,
    workspace: &std::path::Path,
) -> Vec<String> {
    let sent = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen = Arc::clone(&sent);
    let mut builder = Engine::builder().model_provider(Arc::new(CallbackProvider::new(move |req| {
        let system: String = req
            .messages
            .iter()
            .filter(|m| m.role == sven_model::Role::System)
            .map(|m| format!("{:?}", m.content))
            .collect();
        seen.lock().unwrap().push(system);
        vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done]
    })) as Arc<_>);
    if let Some(root) = root {
        builder = builder.project_root(root);
    }
    let engine = builder.build().expect("an engine builds");
    let harness = engine.load_harness_from_str(workflow).expect("loads");
    let mut run = harness
        .start(json!({}))
        .expect("starts")
        .in_workspace(workspace)
        .expect("a directory");
    let outcome = tokio::time::timeout(Duration::from_secs(30), run.execute(RunOptions::new()))
        .await
        .expect("the run ends")
        .expect("an outcome");
    assert!(
        matches!(outcome.result, Some(Ok(_))),
        "{:?}",
        outcome.result
    );
    let sent = sent.lock().unwrap().clone();
    assert!(!sent.is_empty(), "the agent was asked");
    sent
}

#[tokio::test]
async fn the_workspace_agents_md_reaches_every_agent_conversation() {
    let project = tempfile::tempdir().unwrap();
    std::fs::write(
        project.path().join("AGENTS.md"),
        format!("# Rules\n\n{RULE}\n"),
    )
    .unwrap();

    for (how, root) in [
        ("the engine's project root", Some(project.path())),
        ("a workspace named for the run", None),
    ] {
        let sent = systems(WORKFLOW, root, project.path()).await;
        for system in &sent {
            assert!(system.contains(RULE), "{how}: {system}");
        }
    }
}

#[tokio::test]
async fn a_workspace_without_instructions_reads_as_empty_and_a_document_that_asks_none_gets_none() {
    let bare = tempfile::tempdir().unwrap();
    for system in systems(WORKFLOW, None, bare.path()).await {
        assert!(!system.contains(RULE), "{system}");
    }

    let project = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("AGENTS.md"), RULE).unwrap();
    let silent = WORKFLOW.replace(", system: \"{{ run.project_instructions }}\"", "");
    assert_ne!(silent, WORKFLOW);
    for system in systems(&silent, None, project.path()).await {
        assert!(!system.contains(RULE), "{system}");
    }
}
