// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agents that act only once a
// person has agreed, for its clients. If your team needs expertise in
// governing the side effects of long-running agent workflows then you can
// procure our services by sending an email to info@swedishembedded.com.

//! Spec: a loop step's agent asks the server before a call whose tool asks
//! first, the way a turn of the session does: `tool_needs_approval` naming
//! the run, answered by the server's `approve_tool` or `deny_tool`, both
//! journaled on the run's thread. An approved call runs; a denied one does
//! not, and the step goes on. The loop's own gates ask nobody.

use super::*;

use sven_tool_api::Permission;

const MAKE: &str = r#"api_version: "2"
name: make
execution: { limits: { model_turns: 6 } }
gates:
  check:
    command: [sh, -c, 'true']
    timeout: 60
workflow:
  - name: make
    task: "Make the file."
    verify: [check]
"#;

const MAKES: &str = r#"
responses:
  - match_type: contains
    pattern: "Make the file"
    tool_calls:
      - id: touch
        tool: shell
        args:
          shell_command: "touch made.txt"
    after_tool_reply: "made"
"#;

/// Runs `MAKE`, answers the one approval it asks with `answer`, and returns
/// the request, the journal once the run ended, and whether the file exists.
async fn run_answering(answer: Permission) -> (ControlEvent, Vec<sven_journal::Entry>, bool) {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, mut asked) = scripted_session(dir.path(), MAKES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands
        .send(start(id, "r1", MAKE, digest(MAKE)))
        .await
        .unwrap();
    let request = tokio::time::timeout(Duration::from_secs(120), asked.recv())
        .await
        .expect("the step asks")
        .expect("the session is alive");
    let ControlEvent::ToolNeedsApproval { call_id, .. } = &request else {
        panic!("expected an approval request, got {request:?}");
    };
    commands
        .send(SessionCommand::Decide {
            call_id: call_id.clone(),
            answer,
        })
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    task.abort();
    assert!(
        asked.try_recv().is_err(),
        "one call asked: the loop's gate asks nobody"
    );
    (request, entries, dir.path().join("made.txt").exists())
}

/// The run's id and the thread its entries are on.
fn run_of(entries: &[sven_journal::Entry]) -> (String, String) {
    entries
        .iter()
        .find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some((run.clone(), e.thread.clone())),
            _ => None,
        })
        .expect("the run started")
}

/// The approval asked and answered on `thread`, as (tool, approved).
fn approvals_on(entries: &[sven_journal::Entry], thread: &str) -> (Vec<String>, Vec<bool>) {
    let on_thread = entries.iter().filter(|e| e.thread == thread);
    let mut asked = Vec::new();
    let mut answered = Vec::new();
    for entry in on_thread {
        match &entry.body {
            Body::ApprovalAsked { tool, .. } => asked.push(tool.clone()),
            Body::ApprovalAnswered { approved, .. } => answered.push(*approved),
            _ => {}
        }
    }
    (asked, answered)
}

#[tokio::test]
async fn a_steps_call_runs_once_the_server_approves_it() {
    let (request, entries, made) = run_answering(Permission::Allowed).await;
    let (run, thread) = run_of(&entries);
    let ControlEvent::ToolNeedsApproval {
        tool_name,
        run: asking,
        answer_id,
        ..
    } = request
    else {
        unreachable!()
    };
    assert_eq!(tool_name, "shell");
    assert_eq!(
        asking.as_deref(),
        Some(run.as_str()),
        "the request names its run"
    );
    assert_eq!(answer_id, None, "a run is in no answer");
    assert!(made, "the approved call ran");
    assert_eq!(
        approvals_on(&entries, &thread),
        (vec!["shell".to_string()], vec![true])
    );
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
}

#[tokio::test]
async fn a_steps_call_the_server_denies_does_not_run_and_the_step_goes_on() {
    let denied = Permission::Denied {
        reason: Some("not now".into()),
    };
    let (_, entries, made) = run_answering(denied).await;
    let (_, thread) = run_of(&entries);
    assert!(!made, "the denied call did not run");
    assert_eq!(
        approvals_on(&entries, &thread),
        (vec!["shell".to_string()], vec![false])
    );
    assert_eq!(ended(&entries), [RunConclusion::Completed]);
}
