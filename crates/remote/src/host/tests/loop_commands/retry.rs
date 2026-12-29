// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-004 section 7.5, ACT-1, CMD-5): `retry` starts a new attempt
//! of a step with the history kept, only against the step's latest attempt
//! once it has ended or rests Blocked, while the run has not ended. Any other
//! retry is refused with its reason and the refusal is journaled.

use super::continuation::{accepted, refusal, runs_started};
use super::conversation::{prompts, start, verdicts, BLOCKED_REPLIES};
use super::*;

use sven_control::loops::{LoopAction, LoopState};
use sven_vocab::loop_plan::VerdictStatus;

fn retry(session: Uuid, request: &str, run: &str, step: &str, attempt: u64) -> SessionCommand {
    command(
        session,
        request,
        LoopState {
            run: Some(run.into()),
            step: Some(step.into()),
            attempt: Some(attempt),
            ..LoopState::default()
        },
        LoopAction::Retry,
    )
}

#[tokio::test]
async fn a_retry_of_the_blocked_attempt_runs_the_step_again_and_a_stale_one_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), BLOCKED_REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id)).await.unwrap();
    let entries = journal_until(&root, id, |e| {
        verdicts(e).contains(&("one".to_string(), VerdictStatus::Blocked))
    })
    .await;
    let run = runs_started(&entries).pop().unwrap();

    commands
        .send(retry(id, "t1", &run, "one", 2))
        .await
        .unwrap();
    commands
        .send(retry(id, "t2", &run, "two", 1))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| {
        refusal(e, "t1").is_some() && refusal(e, "t2").is_some()
    })
    .await;
    assert!(refusal(&entries, "t1").unwrap().contains("attempt 1"));
    assert!(refusal(&entries, "t2").unwrap().contains("no attempt"));
    assert_eq!(runs_started(&entries).len(), 1, "nothing ran again");

    commands
        .send(retry(id, "t3", &run, "one", 1))
        .await
        .unwrap();
    let asked = |entries: &[sven_journal::Entry]| {
        prompts(entries)
            .iter()
            .filter(|(step, _)| step == "one")
            .count()
    };
    let entries = journal_until(&root, id, |e| asked(e) == 2).await;
    task.abort();
    assert!(accepted(&entries, "t3"));
    assert_eq!(
        runs_started(&entries).len(),
        2,
        "a run that continues the first"
    );
}
