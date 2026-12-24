// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for showing where a long agent run
// stands from its durable record, for its clients. If your team needs
// expertise in event-sourced views of agent work then you can procure our
// services by sending an email to info@swedishembedded.com.

//! Spec (SL-SPEC-002 RUN-4, RUN-5): a task is completed only when its whole
//! step is settled, its checks included; while any part of it runs, it runs.

use sven_journal::{
    run_steps, task_states, AttemptOutcome, Body, Entry, RunConclusion, StepState, Writer,
};

const RUN: &str = "r";

/// The journal of run `RUN` with `bodies` after its start, numbered from 1.
fn journal(bodies: Vec<Body>) -> Vec<Entry> {
    let start = Body::RunStarted {
        run: RUN.into(),
        plan_digest: "p".into(),
        bundle_digest: None,
        input_digest: "i".into(),
    };
    std::iter::once(start)
        .chain(bodies)
        .zip(1..)
        .map(|(body, seq)| Entry {
            conversation: "c".into(),
            thread: "main".into(),
            seq,
            writer: Writer::host("h"),
            at_ms: 0,
            answer_id: None,
            body,
        })
        .collect()
}

fn started(step: &str, primitive: &str) -> Body {
    Body::StepStarted {
        run: RUN.into(),
        step: step.into(),
        primitive: primitive.into(),
        item: None,
        attempt: None,
        environment: None,
        repositories: Vec::new(),
        artifacts_used: Vec::new(),
    }
}

fn ended(step: &str) -> Body {
    Body::AttemptEnded {
        run: RUN.into(),
        step: step.into(),
        outcome: AttemptOutcome::Completed,
        item: None,
        call_id: None,
        duration_ms: None,
        reason: None,
        repositories: Vec::new(),
        artifacts_used: Vec::new(),
    }
}

/// `collect__work` is task `collect`; `write__work` and `write__v0_hold_a0`
/// (its gate) are task `write`; `complete` is no task's.
fn state_of(entries: &[Entry], task: &str) -> Option<StepState> {
    let steps = run_steps(entries, Some(RUN)).unwrap();
    let states = task_states(&steps, |step| {
        (step != "complete").then(|| step.split("__").next().unwrap().to_string())
    });
    states.get(task).map(|status| status.state)
}

#[test]
fn a_task_whose_work_ended_runs_until_the_run_goes_past_its_checks() {
    let mut bodies = vec![
        started("collect__work", "predict"),
        ended("collect__work"),
        started("write__work", "agent"),
        ended("write__work"),
    ];
    // Its work ended and its gate has not started: the task still runs.
    let entries = journal(bodies.clone());
    assert_eq!(state_of(&entries, "write"), Some(StepState::Running));
    assert_eq!(state_of(&entries, "collect"), Some(StepState::Completed));

    bodies.push(started("write__v0_hold_a0", "gate"));
    assert_eq!(
        state_of(&journal(bodies.clone()), "write"),
        Some(StepState::Running)
    );

    bodies.push(ended("write__v0_hold_a0"));
    assert_eq!(
        state_of(&journal(bodies.clone()), "write"),
        Some(StepState::Running),
        "the gate passed, and the walk has not left the task"
    );

    bodies.push(started("complete", "return"));
    assert_eq!(
        state_of(&journal(bodies.clone()), "write"),
        Some(StepState::Completed)
    );
}

#[test]
fn every_started_task_is_settled_once_the_run_ended() {
    let entries = journal(vec![
        started("write__work", "agent"),
        ended("write__work"),
        Body::RunEnded {
            run: RUN.into(),
            conclusion: RunConclusion::Cancelled,
            outcome: None,
            reason: None,
            trajectory: None,
            audit: None,
        },
    ]);
    assert_eq!(state_of(&entries, "write"), Some(StepState::Completed));
}
