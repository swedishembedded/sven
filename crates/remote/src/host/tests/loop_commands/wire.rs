// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering the plan an agent
// follows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-014 PRO-2, PRO-3, RER-1 to RER-3, RER-6): the wire actions
//! of `conversation-loops`: `open`, `start` of the held plan, `fill`,
//! `rerun`, `close`, `save` and `library`. Each has one effect for one request id and is
//! refused against a state that has passed; `rerun` keeps the earlier
//! attempt, marks the steps that read its results stale, and asks for the
//! person's confirmation when the step has an outside effect.

use super::*;

use serde_json::json;
use sven_control::loops::{LoopAction, LoopState};
use sven_interaction::{loop_pane, Capabilities, Model, Source};
use sven_journal::{Body, Content, Role};

const WIRE: &str = r#"api_version: "2"
name: wire
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
inputs:
  topic: { type: string, description: "What to work on" }
variables:
  note: { type: string, description: "A note the first step leaves" }
workflow:
  - name: one
    task: "Do the first thing about {{ inputs.topic }}."
    vars: { note: required }
  - name: two
    task: "Do the second thing."
    vars: { note: read }
  - name: three
    task: "Do the third thing."
"#;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Do the first thing"
    tool_calls:
      - id: f1
        tool: loop
        args: { action: fill, name: note, value: "n" }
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

fn digest(text: &str) -> String {
    sven_sdk::harness_edit::revision_digest(&sven_sdk::parse_revision(text).unwrap())
}

fn cmd(session: Uuid, request: &str, against: LoopState, action: LoopAction) -> SessionCommand {
    command(session, request, against, action)
}

fn on(digest: &str) -> LoopState {
    LoopState {
        revision_digest: Some(digest.into()),
        ..LoopState::default()
    }
}

fn open(session: Uuid, request: &str, text: &str) -> SessionCommand {
    cmd(
        session,
        request,
        LoopState::default(),
        LoopAction::Open {
            revision: text.into(),
            digest: Some(digest(text)),
            source: None,
        },
    )
}

fn fill_topic(session: Uuid, request: &str, d: &str) -> SessionCommand {
    cmd(
        session,
        request,
        on(d),
        LoopAction::Fill {
            field: "topic".into(),
            value: json!("wire-topic"),
            source: sven_vocab::loop_plan::ValueSource::Person,
        },
    )
}

fn start_held(session: Uuid, request: &str, d: &str) -> SessionCommand {
    cmd(
        session,
        request,
        on(d),
        LoopAction::Start {
            revision: String::new(),
            digest: None,
            inputs: json!({}),
            thread: "main".into(),
        },
    )
}

fn count(entries: &[sven_journal::Entry], is: impl Fn(&Body) -> bool) -> usize {
    entries.iter().filter(|e| is(&e.body)).count()
}

fn pane(entries: &[sven_journal::Entry]) -> Option<sven_interaction::LoopPane> {
    let mut model = Model::main(Source::Record);
    model.apply_entries(entries);
    loop_pane(model.snapshot(), Capabilities::all())
}

fn outcome_of(entries: &[sven_journal::Entry], id: &str) -> Option<(bool, String)> {
    entries.iter().find_map(|e| match &e.body {
        Body::CommandAccepted { request_id, .. } if request_id == id => Some((true, String::new())),
        Body::CommandRefused {
            request_id, reason, ..
        } if request_id == id => Some((false, reason.clone())),
        _ => None,
    })
}

async fn until_outcome(
    root: &std::path::Path,
    id: Uuid,
    request: &str,
) -> (bool, String, Vec<sven_journal::Entry>) {
    let entries = journal_until(root, id, |e| outcome_of(e, request).is_some()).await;
    let (ok, why) = outcome_of(&entries, request).unwrap();
    (ok, why, entries)
}

#[tokio::test]
async fn open_fill_and_start_of_the_held_plan_have_one_effect_for_one_request_id() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(WIRE);

    for _ in 0..2 {
        commands.send(open(id, "r1", WIRE)).await.unwrap();
    }
    for _ in 0..2 {
        commands.send(fill_topic(id, "r2", &d)).await.unwrap();
    }
    for _ in 0..2 {
        commands.send(start_held(id, "r3", &d)).await.unwrap();
    }
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    commands.send(SessionCommand::ReportGoal).await.unwrap();
    task.abort();

    assert_eq!(ended(&entries), [RunConclusion::Completed]);
    assert_eq!(
        count(&entries, |b| matches!(b, Body::LoopRevisionAccepted { .. })),
        1
    );
    assert_eq!(
        count(&entries, |b| matches!(
            b,
            Body::LoopFilled { run: None, .. }
        )),
        1
    );
    assert_eq!(count(&entries, |b| matches!(b, Body::RunStarted { .. })), 1);
    for request in ["r1", "r2", "r3"] {
        let seen = entries
            .iter()
            .filter(|e| matches!(&e.body, Body::CommandAccepted { request_id, .. } if request_id == request))
            .count();
        assert_eq!(seen, 1, "{request}");
    }
    // The value the person gave is the run's input, and its source is the person's.
    assert!(entries.iter().any(|e| matches!(
        &e.body,
        Body::Message { role: Role::Host, content: Content::Inline { text }, .. } if text.contains("wire-topic")
    )));
    assert!(entries.iter().any(|e| matches!(
        &e.body,
        Body::LoopFilled {
            source: sven_vocab::loop_plan::ValueSource::Person,
            ..
        }
    )));
}

#[tokio::test]
async fn each_action_is_refused_against_a_state_that_has_passed_and_the_refusal_is_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(WIRE);

    commands.send(open(id, "r1", WIRE)).await.unwrap();
    // Made against a revision that is not the held one.
    commands
        .send(fill_topic(id, "r2", "not-the-digest"))
        .await
        .unwrap();
    commands
        .send(start_held(id, "r3", "not-the-digest"))
        .await
        .unwrap();
    commands
        .send(cmd(id, "r4", on("not-the-digest"), LoopAction::Close))
        .await
        .unwrap();
    // A start with no revision and no digest does not say what it starts.
    commands
        .send(cmd(
            id,
            "r5",
            LoopState::default(),
            LoopAction::Start {
                revision: String::new(),
                digest: None,
                inputs: json!({}),
                thread: "main".into(),
            },
        ))
        .await
        .unwrap();
    // A plan that does not compile is not held.
    commands
        .send(cmd(
            id,
            "r6",
            LoopState::default(),
            LoopAction::Open {
                revision: "name: x\nworkflow: []\n".into(),
                digest: None,
                source: None,
            },
        ))
        .await
        .unwrap();
    let (ok, _, entries) = until_outcome(&root, id, "r6").await;
    assert!(!ok);
    for request in ["r2", "r3", "r4", "r5"] {
        let (ok, why) = outcome_of(&entries, request).unwrap();
        assert!(!ok, "{request}: {why}");
    }
    // The plan is as it was, and a close against its digest is taken.
    commands
        .send(cmd(id, "r7", on(&d), LoopAction::Close))
        .await
        .unwrap();
    let (ok, _, entries) = until_outcome(&root, id, "r7").await;
    task.abort();
    assert!(ok);
    assert!(
        pane(&entries).is_none(),
        "a closed conversation has no loop"
    );
    assert_eq!(count(&entries, |b| matches!(b, Body::RunStarted { .. })), 0);
}

async fn completed_wire_run(
    dir: &std::path::Path,
    replies: &str,
) -> (
    mpsc::Sender<SessionCommand>,
    tokio::task::JoinHandle<()>,
    std::path::PathBuf,
    Uuid,
    String,
    Vec<sven_journal::Entry>,
) {
    let (actor, _sent, _asked) = scripted_session(dir, replies).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(WIRE);
    commands.send(open(id, "r1", WIRE)).await.unwrap();
    commands.send(fill_topic(id, "r2", &d)).await.unwrap();
    commands.send(start_held(id, "r3", &d)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    let run = entries
        .iter()
        .rev()
        .find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })
        .unwrap();
    (commands, task, root, id, run, entries)
}

fn rerun(
    session: Uuid,
    request: &str,
    run: &str,
    step: &str,
    with_stale: bool,
    confirm: bool,
) -> SessionCommand {
    cmd(
        session,
        request,
        LoopState {
            run: Some(run.into()),
            ..LoopState::default()
        },
        LoopAction::Rerun {
            step: step.into(),
            item: None,
            with_stale,
            confirm,
        },
    )
}

fn started(entries: &[sven_journal::Entry], step: &str) -> usize {
    count(
        entries,
        |b| matches!(b, Body::StepStarted { step: s, .. } if s.starts_with(step)),
    )
}

#[tokio::test]
async fn rerun_keeps_the_earlier_attempt_and_marks_the_steps_that_read_its_results_stale() {
    let dir = tempfile::tempdir().unwrap();
    let (commands, task, root, id, run, before) = completed_wire_run(dir.path(), REPLIES).await;
    let one_before = started(&before, "one");
    assert!(one_before >= 1);

    commands
        .send(rerun(id, "r4", &run, "one", false, false))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| ended(e).len() == 2).await;
    commands.send(SessionCommand::ReportGoal).await.unwrap();
    task.abort();

    let (ok, why) = outcome_of(&entries, "r4").unwrap();
    assert!(ok, "{why}");
    assert!(
        started(&entries, "one") > one_before,
        "the step ran again, a new attempt, and the first stays in the record"
    );
    assert_eq!(
        started(&entries, "two"),
        started(&before, "two"),
        "the step that read its results was carried, not run again"
    );
    let pane = pane(&entries).unwrap();
    let rows: Vec<(String, bool)> = pane
        .rows
        .iter()
        .map(|r| (r.name.clone(), r.stale))
        .collect();
    assert_eq!(
        rows[..2],
        [("one".to_string(), false), ("two".to_string(), true)],
        "{rows:?}"
    );
}

#[tokio::test]
async fn rerun_with_stale_runs_the_steps_that_read_its_results_again_too() {
    let dir = tempfile::tempdir().unwrap();
    let (commands, task, root, id, run, before) = completed_wire_run(dir.path(), REPLIES).await;
    commands
        .send(rerun(id, "r4", &run, "one", true, false))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| ended(e).len() == 2).await;
    task.abort();
    assert!(started(&entries, "two") > started(&before, "two"));
    assert!(pane(&entries).unwrap().rows.iter().all(|r| !r.stale));
}

/// The turn of the goal asks for an approval that nobody gives, so the goal
/// stays active.
const GOAL_WAITS: &str = r#"
  - match_type: contains
    pattern: "make it better"
    tool_calls:
      - id: waits
        tool: shell
        args:
          shell_command: "touch /dev/null"
    after_tool_reply: "better"
"#;

#[tokio::test]
async fn rerun_is_refused_against_another_run_for_an_unknown_step_and_while_a_goal_is_active() {
    let dir = tempfile::tempdir().unwrap();
    let replies = format!("{}{GOAL_WAITS}", REPLIES.trim_end());
    let (commands, task, root, id, run, _) = completed_wire_run(dir.path(), &replies).await;
    commands
        .send(rerun(id, "r4", "not-the-run", "one", false, false))
        .await
        .unwrap();
    commands
        .send(rerun(id, "r5", &run, "nope", false, false))
        .await
        .unwrap();
    let (_, _, entries) = until_outcome(&root, id, "r5").await;
    let (ok, why) = outcome_of(&entries, "r4").unwrap();
    assert!(!ok && why.contains("no longer the current"), "{why}");
    let (ok, why) = outcome_of(&entries, "r5").unwrap();
    assert!(!ok && why.contains("no step `nope`"), "{why}");
    assert_eq!(ended(&entries).len(), 1, "nothing ran again");

    // A goal that is active owns the conversation: no step runs again.
    commands
        .send(SessionCommand::Input(answers::Input {
            text: "/goal make it better".into(),
            answer_id: Some("g".into()),
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            trace: None,
            invoke: None,
        }))
        .await
        .unwrap();
    journal_until(&root, id, |e| {
        count(e, |b| matches!(b, Body::ApprovalAsked { .. })) > 0
    })
    .await;
    commands
        .send(rerun(id, "r6", &run, "one", false, false))
        .await
        .unwrap();
    let (_, _, entries) = until_outcome(&root, id, "r6").await;
    task.abort();
    let (ok, why) = outcome_of(&entries, "r6").unwrap();
    assert!(!ok && why.contains("goal"), "{why}");
}

const EFFECT: &str = r#"api_version: "2"
name: effect
agent: { context: conversation }
execution: { limits: { steps: 50, model_turns: 30 } }
workflow:
  - name: one
    task: "Do the first thing."
  - name: push
    description: Push to origin
    command: "true"
    effect: external
"#;

#[tokio::test]
async fn rerun_of_a_step_with_an_outside_effect_needs_the_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(EFFECT);
    commands.send(open(id, "r1", EFFECT)).await.unwrap();
    commands.send(start_held(id, "r2", &d)).await.unwrap();
    let entries = journal_until(&root, id, |e| !ended(e).is_empty()).await;
    let run = entries
        .iter()
        .find_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })
        .unwrap();
    commands
        .send(rerun(id, "r3", &run, "push", false, false))
        .await
        .unwrap();
    let (_, _, entries) = until_outcome(&root, id, "r3").await;
    let (ok, why) = outcome_of(&entries, "r3").unwrap();
    assert!(
        !ok && why.contains("outside the conversation") && why.contains("confirm"),
        "{why}"
    );
    assert_eq!(ended(&entries).len(), 1);
    commands
        .send(rerun(id, "r4", &run, "push", false, true))
        .await
        .unwrap();
    let entries = journal_until(&root, id, |e| ended(e).len() == 2).await;
    task.abort();
    assert!(outcome_of(&entries, "r4").unwrap().0);
}

#[tokio::test]
async fn an_action_this_host_does_not_know_is_refused_and_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    // What an older host reads of an action a later release adds.
    commands
        .send(cmd(id, "r1", LoopState::default(), LoopAction::Unknown))
        .await
        .unwrap();
    let (ok, why, _) = until_outcome(&root, id, "r1").await;
    task.abort();
    assert!(!ok && why.contains("does not know"), "{why}");
}

/// A plan whose step names the value its input is filled with.
const LITERAL: &str = r#"api_version: "2"
name: literal
description: Review one module
agent: { context: conversation }
inputs:
  topic: { type: string, description: "The module to review" }
execution: { limits: { model_turns: 20 } }
workflow:
  - name: review
    task: "Review the payments module."
"#;

fn save(session: Uuid, request: &str, d: &str, template: bool, keep: bool) -> SessionCommand {
    cmd(
        session,
        request,
        on(d),
        LoopAction::Save {
            name: Some("kept".into()),
            as_new: false,
            template,
            keep_literals: keep,
        },
    )
}

fn result_of(entries: &[sven_journal::Entry], id: &str) -> Option<serde_json::Value> {
    entries.iter().find_map(|e| match &e.body {
        Body::CommandAccepted {
            request_id, result, ..
        } if request_id == id => result.clone(),
        _ => None,
    })
}

#[tokio::test]
async fn a_persons_save_keeps_the_held_plan_once_and_the_library_lists_it() {
    let dir = tempfile::tempdir().unwrap();
    // The project's library exists: sven never creates `.agents` (SAV-4).
    std::fs::create_dir(dir.path().join(".agents")).unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(LITERAL);

    commands.send(open(id, "r1", LITERAL)).await.unwrap();
    for _ in 0..2 {
        commands
            .send(save(id, "r2", &d, false, false))
            .await
            .unwrap();
    }
    commands
        .send(cmd(
            id,
            "r3",
            LoopState::default(),
            LoopAction::Library {
                query: Some("kept".into()),
            },
        ))
        .await
        .unwrap();
    let (ok, why, entries) = until_outcome(&root, id, "r3").await;
    task.abort();

    assert!(ok, "{why}");
    let saved = dir.path().join(".agents/loops/kept/harness.yaml");
    assert_eq!(std::fs::read_to_string(saved).unwrap(), LITERAL);
    let accepted = entries
        .iter()
        .filter(
            |e| matches!(&e.body, Body::CommandAccepted { request_id, .. } if request_id == "r2"),
        )
        .count();
    assert_eq!(accepted, 1, "one effect for one request id");
    let listed = result_of(&entries, "r3").unwrap();
    let loops = listed["loops"].as_array().unwrap();
    let kept = loops.iter().find(|l| l["name"] == "kept").expect("listed");
    assert_eq!(kept["description"], "Review one module");
    assert_eq!(kept["inputs"][0]["name"], "topic");
    assert!(
        !listed.to_string().contains("payments"),
        "a listing holds names, descriptions and inputs, never a plan's steps"
    );
}

#[tokio::test]
async fn a_template_save_over_the_wire_is_refused_while_a_step_holds_a_filled_value() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".agents")).unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(LITERAL);

    commands.send(open(id, "r1", LITERAL)).await.unwrap();
    commands
        .send(cmd(
            id,
            "r2",
            on(&d),
            LoopAction::Fill {
                field: "topic".into(),
                value: json!("payments"),
                source: sven_vocab::loop_plan::ValueSource::Person,
            },
        ))
        .await
        .unwrap();
    commands
        .send(save(id, "r3", &d, true, false))
        .await
        .unwrap();
    // A save made against another revision is refused too.
    commands
        .send(save(id, "r4", "not-the-digest", false, false))
        .await
        .unwrap();
    commands.send(save(id, "r5", &d, true, true)).await.unwrap();
    let (ok, _, entries) = until_outcome(&root, id, "r5").await;
    task.abort();

    let (accepted, why) = outcome_of(&entries, "r3").unwrap();
    assert!(
        !accepted && why.contains("payments") && why.contains("review"),
        "{why}"
    );
    let (accepted, _) = outcome_of(&entries, "r4").unwrap();
    assert!(!accepted);
    assert!(ok, "the person can keep the literal");
    let template =
        std::fs::read_to_string(dir.path().join(".agents/loops/kept/harness.yaml")).unwrap();
    assert!(template.contains("payments"), "{template}");
}

/// Spec (SL-SPEC-014 SAV-1): a plan saved as a loop is that loop from then
/// on, so the pane offers no update until the plan differs from it; a later
/// edit makes it differ, and then "Update" and "Save as a new loop" show.
#[tokio::test]
async fn a_save_makes_the_plan_that_loop_and_an_edit_makes_it_differ() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join(".agents")).unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(LITERAL);

    commands.send(open(id, "r1", LITERAL)).await.unwrap();
    commands
        .send(save(id, "r2", &d, false, false))
        .await
        .unwrap();
    let (ok, why, entries) = until_outcome(&root, id, "r2").await;
    assert!(ok, "{why}");
    let saved = pane(&entries).expect("a pane");
    assert_eq!(saved.source.as_deref(), Some("kept"));
    assert!(!saved.differs_from_source);

    commands
        .send(cmd(
            id,
            "r3",
            on(&d),
            LoopAction::Edit {
                ops: vec![json!({"op": "set", "path": "tasks.review.task",
                                 "value": "Review the billing module."})],
            },
        ))
        .await
        .unwrap();
    let (ok, why, entries) = until_outcome(&root, id, "r3").await;
    task.abort();
    assert!(ok, "{why}");
    let edited = pane(&entries).expect("a pane");
    assert_eq!(edited.source.as_deref(), Some("kept"));
    assert!(edited.differs_from_source, "the edit made it differ");
}

/// Spec (SL-SPEC-014 RER-2): "Leave it" is accepted for a step of the plan
/// and recorded as the accepted command's result, which is where the pane
/// reads it from; a step the plan does not have is refused.
#[tokio::test]
async fn leaving_a_stale_step_is_recorded_and_an_unknown_step_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(WIRE);
    let keep = |request: &str, step: &str| {
        cmd(
            id,
            request,
            on(&d),
            LoopAction::KeepStale { step: step.into() },
        )
    };

    commands.send(open(id, "r1", WIRE)).await.unwrap();
    commands.send(keep("r2", "one")).await.unwrap();
    commands.send(keep("r3", "nope")).await.unwrap();
    let (_, _, entries) = until_outcome(&root, id, "r3").await;
    task.abort();

    assert_eq!(
        result_of(&entries, "r2"),
        Some(json!({"kept_stale": "one"}))
    );
    let (accepted, why) = outcome_of(&entries, "r3").unwrap();
    assert!(!accepted && why.contains("nope"), "{why}");
}

/// A hosted host runs no loops: a loop can always run commands, and its
/// sessions run no programs. Each loop command is refused, with what to do,
/// and recorded; no plan is held and no run starts, whatever the plan holds.
#[tokio::test]
async fn a_hosted_host_refuses_every_loop_command_and_starts_nothing() {
    const COMMAND: &str = r#"api_version: "2"
name: probe
agent: { context: conversation }
execution: { limits: { model_turns: 4 } }
workflow:
  - name: run
    command: [sh, -c, "true"]
"#;
    let dir = tempfile::tempdir().unwrap();
    let (mut actor, _sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    Arc::get_mut(&mut actor.context)
        .expect("the actor's context")
        .hosted = true;
    let (root, id) = (actor.context.sessions.journal_root(), actor.id);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    let d = digest(COMMAND);

    commands.send(open(id, "r1", COMMAND)).await.unwrap();
    commands.send(start_held(id, "r2", &d)).await.unwrap();
    let (_, _, entries) = until_outcome(&root, id, "r2").await;
    task.abort();

    for request in ["r1", "r2"] {
        let (accepted, why) = outcome_of(&entries, request).unwrap();
        assert!(!accepted, "{request}");
        assert!(
            why.contains("move it to an environment"),
            "{request}: {why}"
        );
    }
    assert_eq!(
        count(&entries, |b| matches!(b, Body::LoopRevisionAccepted { .. })),
        0
    );
    assert_eq!(count(&entries, |b| matches!(b, Body::RunStarted { .. })), 0);
}
