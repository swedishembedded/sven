// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in packaging agent workflows with
// the skills and scripts they run then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec: a loop revision that carries skills and scripts runs with them. The
//! scripts of `bin/` are found by the commands the run's gates start, the
//! skills are where the agents find skills, and a loop that declares the
//! input `package_dir` is given the directory the package was written to.

use super::*;

use std::collections::BTreeMap;

use sven_harness_spec::resources::Resource;
use sven_sdk::harness_plan::HarnessBundle;

const DOCUMENT: &str = r#"api_version: "2"
name: packaged
execution: { limits: { model_turns: 6 } }
inputs:
  package_dir: { type: string }
gates:
  stamp:
    command: [sh, -c, 'stamp > stamped && cp "$0/skills/demo/SKILL.md" copied', "{{ inputs.package_dir }}"]
    timeout: 60
workflow:
  - name: work
    task: "Work."
    verify: [stamp]
"#;

const SKILL: &str = "---\nname: demo\ndescription: A demo skill.\n---\nUse it.\n";

fn resource(content: &str, executable: bool) -> Resource {
    Resource {
        content: content.as_bytes().to_vec(),
        executable,
    }
}

#[tokio::test]
async fn a_run_finds_its_packages_scripts_and_skills_and_is_told_where_the_package_is() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    let bundle = HarnessBundle {
        document: DOCUMENT.into(),
        resources: BTreeMap::from([
            (
                "bin/stamp".into(),
                resource("#!/bin/sh\necho stamped\n", true),
            ),
            ("skills/demo/SKILL.md".into(), resource(SKILL, false)),
        ]),
        ..HarnessBundle::default()
    };
    let text = serde_yaml::to_string(&bundle).unwrap();
    commands
        .send(start(id, "r1", &text, digest(&text)))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();

    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
    assert_eq!(
        read("stamped"),
        "stamped\n",
        "bin/ is first on the gate's PATH"
    );
    assert_eq!(read("copied"), SKILL, "package_dir is where the package is");
    // The run's agents hold the package's skills in memory; nothing of the
    // package reaches the workspace's skill roots (SL-SPEC-011 LSK-1).
    assert!(
        !dir.path().join(".agents").exists(),
        "the package's skills stay out of the workspace"
    );
}

fn kinds(entries: &[sven_journal::Entry]) -> Vec<&'static str> {
    entries.iter().map(|e| e.body.kind()).collect()
}

#[tokio::test]
async fn a_run_whose_declared_toolkit_does_not_start_never_completes() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    let bundle = HarnessBundle {
        document: GREET.into(),
        resources: BTreeMap::from([(
            "mcp.yaml".into(),
            resource(
                "servers: {absent: {command: no-such-toolkit-program, timeout_secs: 2}}\n",
                false,
            ),
        )]),
        ..HarnessBundle::default()
    };
    let text = serde_yaml::to_string(&bundle).unwrap();
    commands
        .send(start(id, "r1", &text, digest(&text)))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| {
        !outcomes(e).is_empty() && (!ended(e).is_empty() || !outcomes(e)[0].1)
    })
    .await;
    task.abort();

    assert!(
        !ended(&entries).contains(&RunConclusion::Completed),
        "a toolkit that does not start fails the run before its first step: {:?}",
        kinds(&entries)
    );
}

#[tokio::test]
async fn a_start_without_a_digest_is_accepted_and_names_the_digest_the_host_computed() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(command(
            id,
            "r1",
            LoopState::default(),
            LoopAction::Start {
                revision: GREET.into(),
                digest: None,
                inputs: json!({}),
                thread: "main".into(),
            },
        ))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();

    let seen = outcomes(&entries);
    assert!(seen[0].1, "accepted: {seen:?}");
    assert_eq!(
        seen[0].2.clone().unwrap().revision_digest,
        Some(digest(GREET)),
        "the host answers the digest later commands name"
    );
}
