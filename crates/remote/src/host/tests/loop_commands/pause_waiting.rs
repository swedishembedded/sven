// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for pausing long-running agent
// workflows at the moment a person asks, for its clients. If your team needs
// expertise in human oversight of agents that wait for approvals then you can
// procure our services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-014 PLY-6): a pause takes effect while the step's turn in
//! the conversation waits for the person. Such a turn never ends by itself,
//! so the pause ends it as the person's stop does: its question is withdrawn,
//! the run rests Paused, and nothing waits afterwards. A resume asks again.

use super::*;

use sven_tool_api::Permission;

const FLOW: &str = r#"api_version: "2"
name: pausable
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
workflow:
  - name: make
    task: "Make the file."
"#;

/// The step's turn calls `shell`, which asks the server to approve it.
const ASKS: &str = r#"
responses:
  - match_type: contains
    pattern: "Make the file"
    tool_calls:
      - id: touch
        tool: shell
        args:
          shell_command: "touch /dev/null"
    after_tool_reply: "made"
"#;

fn on_run(run: &str) -> LoopState {
    LoopState {
        run: Some(run.into()),
        ..LoopState::default()
    }
}

fn run_id(entries: &[sven_journal::Entry]) -> Option<String> {
    entries.iter().find_map(|e| match &e.body {
        Body::RunStarted { run, .. } => Some(run.clone()),
        _ => None,
    })
}

fn count(entries: &[sven_journal::Entry], is: impl Fn(&Body) -> bool) -> usize {
    entries.iter().filter(|e| is(&e.body)).count()
}

/// The next approval the session asks for, as its call id.
async fn next_ask(asked: &mut mpsc::Receiver<ControlEvent>) -> String {
    let ask = tokio::time::timeout(Duration::from_secs(120), asked.recv())
        .await
        .expect("the step's turn asks")
        .expect("the session is alive");
    let ControlEvent::ToolNeedsApproval { call_id, .. } = ask else {
        panic!("expected an approval request, got {ask:?}");
    };
    call_id
}

#[tokio::test]
async fn a_pause_ends_the_turn_waiting_for_approval_and_a_resume_asks_again() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, mut asked) = scripted_session(dir.path(), ASKS).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(command(
            id,
            "r1",
            LoopState::default(),
            LoopAction::Start {
                revision: FLOW.into(),
                digest: Some(digest(FLOW)),
                inputs: json!({}),
                thread: "main".into(),
            },
        ))
        .await
        .unwrap();
    // The turn waits for the person's approval of its call; nobody answers.
    next_ask(&mut asked).await;
    let entries = journal_until(&root, id, |e| run_id(e).is_some()).await;
    let run = run_id(&entries).unwrap();

    commands
        .send(command(id, "r2", on_run(&run), LoopAction::Pause))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;

    let seen = outcomes(&entries);
    assert_eq!(
        seen.iter()
            .map(|(r, ok, _)| (r.as_str(), *ok))
            .collect::<Vec<_>>(),
        [("r1", true), ("r2", true)],
        "the pause is accepted: {seen:?}"
    );
    assert_eq!(
        ended(&entries),
        [RunConclusion::Stopped],
        "the run rests paused"
    );
    assert_eq!(
        count(&entries, |b| matches!(b, Body::TurnEnded { .. })),
        1,
        "the turn that waited for the person ended, once"
    );
    assert!(
        asked.try_recv().is_err(),
        "nothing asks for approval after the pause"
    );

    commands
        .send(command(id, "r3", on_run(&run), LoopAction::Resume))
        .await
        .unwrap();
    let call_id = next_ask(&mut asked).await;
    commands
        .send(SessionCommand::Decide {
            call_id,
            answer: Permission::Allowed,
        })
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| {
        count(e, |b| {
            matches!(b, Body::ApprovalAnswered { approved: true, .. })
        }) == 1
    })
    .await;
    task.abort();

    let seen = outcomes(&entries);
    assert!(
        seen.iter().any(|(r, ok, _)| r == "r3" && *ok),
        "the resume is accepted: {seen:?}"
    );
    assert_eq!(
        count(&entries, |b| matches!(b, Body::ApprovalAsked { .. })),
        2,
        "the resumed step asked again"
    );
}
