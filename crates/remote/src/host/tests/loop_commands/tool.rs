// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for letting an agent make and
// follow a plan inside the conversation a person works in, for its clients.
// If your team needs expertise in remotely driven agent sessions then you
// can procure our services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-014 PRO-6, JRN-6, CAP-5, EDT-3): the model's `loop` tool
//! reaches the session's own loop host. A plan it writes is in the journal
//! as a revision that names who made it, with its outline; a start it asks
//! for in a turn the person started runs the plan in the conversation.

use super::*;

use sven_journal::Role;
use sven_vocab::loop_plan::ChangedBy;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "make a plan"
    tool_calls:
      - id: w1
        tool: loop
        args:
          action: write
          document: "name: two-steps\nworkflow:\n  - { name: one, task: \"Do the first thing.\" }\n  - { name: two, task: \"Do the second thing.\" }\n"
    after_tool_reply: "planned"
  - match_type: contains
    pattern: "add a step"
    tool_calls:
      - id: e1
        tool: loop
        args:
          action: edit
          ops:
            - { op: add, step: three, with: "task: \"Do the third thing.\"", after: two }
    after_tool_reply: "added"
  - match_type: contains
    pattern: "please go ahead"
    tool_calls:
      - id: s1
        tool: loop
        args: { action: control, do: start }
    after_tool_reply: "started"
  - match_type: contains
    pattern: "Do the first thing"
    tool_calls:
      - id: c1
        tool: loop
        args: { action: report, status: done, evidence: "one done" }
    after_tool_reply: "one done"
  - match_type: contains
    pattern: "Do the second thing"
    tool_calls:
      - id: c2
        tool: loop
        args: { action: report, status: done, evidence: "two done" }
    after_tool_reply: "two done"
  - match_type: contains
    pattern: "Do the third thing"
    tool_calls:
      - id: c3
        tool: loop
        args: { action: report, status: done, evidence: "three done" }
    after_tool_reply: "three done"
"#;

fn said(text: &str, answer: &str) -> SessionCommand {
    SessionCommand::Input(answers::Input {
        text: text.into(),
        answer_id: Some(answer.into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        trace: None,
        invoke: None,
    })
}

fn revisions(
    entries: &[sven_journal::Entry],
) -> Vec<(Option<ChangedBy>, Vec<String>, Vec<String>)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::LoopRevisionAccepted {
                by,
                operations,
                outline,
                ..
            } => Some((
                *by,
                operations.clone(),
                outline
                    .iter()
                    .flat_map(|o| {
                        o.steps
                            .iter()
                            .filter(|s| s.protected)
                            .map(|s| s.name.clone())
                    })
                    .collect(),
            )),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn the_model_makes_edits_and_starts_the_conversations_loop_and_the_journal_says_who() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let block = actor.loops.block.clone();
    assert_eq!(
        block.get(),
        None,
        "a conversation with no loop says nothing about loops"
    );
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(said("please make a plan", "a1"))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| revisions(e).len() == 1).await;
    assert_eq!(
        revisions(&entries)[0],
        (
            Some(ChangedBy::ModelInPersonTurn),
            vec!["write a document".to_string()],
            Vec::new()
        ),
        "the model's own steps are not protected"
    );
    assert!(
        !entries
            .iter()
            .any(|e| matches!(e.body, Body::RunStarted { .. })),
        "a written plan is Ready, not run"
    );
    // The requests of a person's turn carry the loop block (AWR-2).
    let said_block = loop {
        if let Some(text) = block.get() {
            break text;
        }
        tokio::task::yield_now().await;
    };
    assert!(
        said_block.contains("two-steps") && said_block.contains("Ready"),
        "{said_block}"
    );
    assert!(said_block.chars().count() <= 1200);

    commands.send(said("now add a step", "a2")).await.unwrap();
    let entries = journal_until(&root, id, |e| revisions(e).len() == 2).await;
    assert_eq!(revisions(&entries)[1].1, ["add step three"]);

    commands.send(said("please go ahead", "a3")).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    let steps: Vec<_> = entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::Message {
                role: Role::Host,
                origin: Some(sven_vocab::loop_plan::MessageOrigin::Loop { step, .. }),
                ..
            } => Some(step.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(steps, ["one", "two", "three"]);
}
