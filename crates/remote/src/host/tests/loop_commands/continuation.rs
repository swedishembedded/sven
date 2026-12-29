// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in resumable, verifiable agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Spec (SL-SPEC-002 RUN-3 to RUN-6, RUN-8): an edit of a loop while a run
//! works supersedes the run, and a run of the new revision continues it,
//! carrying over what is still true; an edit of a task the run started is
//! refused; a task with an outside effect that a restart interrupted waits
//! for a person; a host that restarts resumes its runs under their ids, and
//! a run that waited for a person waits again.
//!
//! Nothing here waits for time. A run is held where the test wants it by a
//! command that reads a named pipe, and released by writing to the pipe. The
//! test waits for the host's own uploads (each journal change is one) and
//! looks at the journal after each.

use super::*;

use serde_json::json;
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, Entry, RunConclusion};
use sven_vocab::{HarnessEvent, Resolution};

/// The tasks `collect` and `polish` are model turns; `write` is held at its
/// check until the test writes to `hold.fifo`.
const REPORT: &str = r#"api_version: "2"
name: report
execution: { limits: { model_turns: 12 } }
gates:
  hold:
    command: [sh, -c, 'read line < hold.fifo']
    timeout: 600
workflow:
  - name: collect
    model_only: true
    task: "Collect one fact."
  - name: write
    task: "Write the draft."
    verify: [hold]
  - name: polish
    model_only: true
    task: "Polish the draft."
"#;

const REPLIES: &str = r#"
responses:
  - match_type: contains
    pattern: "Collect"
    reply: "a fact"
  - match_type: contains
    pattern: "Write"
    reply: "a draft"
  - match_type: contains
    pattern: "Polish"
    reply: "polished"
  - match_type: contains
    pattern: "Shorten"
    reply: "short"
  - match_type: contains
    pattern: "Announce"
    reply: "announced"
  - match_type: contains
    pattern: "Plan"
    reply: "a plan"
"#;

/// `deploy` acts (it appends to `ran.txt` and says so on `ack.fifo`) and is
/// held until the test writes to `hold.fifo`; it declares an effect outside the machine.
const RELEASE: &str = r#"api_version: "2"
name: release
execution: { limits: { model_turns: 6 } }
workflow:
  - name: deploy
    effect: external
    command:
      run: |
        echo deploy >> ran.txt
        echo > ack.fifo
        read line < hold.fifo
  - name: announce
    model_only: true
    task: "Announce the release."
"#;

/// A plan that a person reviews before it is built.
const REVIEWED: &str = r#"api_version: "2"
name: reviewed
execution: { limits: { model_turns: 6 } }
gates:
  review:
    person:
      instructions: "Is this plan sound?"
workflow:
  - name: plan
    model_only: true
    task: "Plan the work."
    verify: [review]
"#;

fn digest(text: &str) -> String {
    sven_sdk::harness_edit::revision_digest(&sven_sdk::parse_revision(text).unwrap())
}

fn command(session: Uuid, request: &str, against: LoopState, action: LoopAction) -> SessionCommand {
    SessionCommand::Loop(LoopCommand {
        session_id: session,
        request_id: request.into(),
        against,
        action,
    })
}

fn start(session: Uuid, request: &str, text: &str) -> SessionCommand {
    command(
        session,
        request,
        LoopState::default(),
        LoopAction::Start {
            revision: text.into(),
            digest: Some(digest(text)),
            inputs: json!({}),
            thread: "main".into(),
        },
    )
}

fn edit_task(
    session: Uuid,
    request: &str,
    against: &str,
    task: &str,
    text: &str,
) -> SessionCommand {
    command(
        session,
        request,
        LoopState {
            revision_digest: Some(against.into()),
            ..LoopState::default()
        },
        LoopAction::Edit {
            ops: vec![json!({"op": "set", "path": format!("tasks.{task}.task"), "value": text})],
        },
    )
}

/// A named pipe, open for reading and writing here so that neither side
/// ever waits for the other to open it.
struct Pipe(std::fs::File);

impl Pipe {
    fn at(dir: &std::path::Path, name: &str) -> Self {
        let pipe = dir.join(name);
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.is_ok_and(|s| s.success()), "mkfifo");
        Self(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe)
                .unwrap(),
        )
    }

    /// Lets every command held on this pipe go on (one line each; two cover
    /// a command that a restart left behind).
    fn release(&mut self) {
        use std::io::Write;
        self.0.write_all(b"\n\n").unwrap();
    }

    /// Blocks, off the runtime's threads, until a command wrote to the pipe.
    async fn heard(mut self) {
        let heard = tokio::task::spawn_blocking(move || {
            use std::io::Read;
            self.0.read(&mut [0u8; 1])
        });
        let heard = tokio::time::timeout(Duration::from_secs(120), heard).await;
        assert!(matches!(heard, Ok(Ok(Ok(1)))), "the command never reported");
    }
}

/// What a test waits on: the host's uploads (each journal change is one) and
/// the loop's record being written. After each it reads the journal again;
/// nothing here depends on how long anything takes, and a generous guard
/// ends a hang.
struct Watch {
    sent: mpsc::Receiver<Upload>,
    written: Arc<tokio::sync::Notify>,
    root: std::path::PathBuf,
    session: Uuid,
    store: crate::sessions::SessionStore,
}

impl Watch {
    fn of(actor: &SessionActor, sent: mpsc::Receiver<Upload>) -> Self {
        Self {
            sent,
            written: Arc::clone(&actor.loops.kept_written),
            root: actor.context.sessions.journal_root(),
            session: actor.id,
            store: actor.context.sessions.clone(),
        }
    }

    fn entries(&self) -> Vec<Entry> {
        sven_journal::read(&self.root, &self.session.to_string()).unwrap_or_default()
    }

    /// The loop's record: what a restart would find.
    fn kept(&self) -> Option<crate::sessions::KeptRun> {
        self.store.load_loop(self.session)?.run
    }

    /// Whether the kept checkpoint's trace shows a step whose id starts
    /// with `prefix` started.
    fn kept_started(&self, prefix: &str) -> bool {
        self.kept()
            .and_then(|run| serde_json::to_string(&run.checkpoint?).ok())
            .is_some_and(|checkpoint| checkpoint.contains(&format!("\"step\":\"{prefix}")))
    }

    async fn until(&mut self, done: impl Fn(&Self, &[Entry]) -> bool) -> Vec<Entry> {
        loop {
            let entries = self.entries();
            if done(self, &entries) {
                return entries;
            }
            let guard = Duration::from_secs(120);
            let woke = tokio::select! {
                upload = self.sent.recv() => upload.is_some(),
                () = self.written.notified() => true,
                () = tokio::time::sleep(guard) => false,
            };
            assert!(
                woke,
                "the host went quiet before the journal got there: {:?}",
                entries.iter().map(|e| e.body.kind()).collect::<Vec<_>>()
            );
        }
    }
}

pub(super) fn runs_started(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::RunStarted { run, .. } => Some(run.clone()),
            _ => None,
        })
        .collect()
}

fn run_ended(entries: &[Entry], run: &str) -> Option<RunConclusion> {
    entries.iter().find_map(|e| match &e.body {
        Body::RunEnded {
            run: ended,
            conclusion,
            ..
        } if ended == run => Some(*conclusion),
        _ => None,
    })
}

/// Whether `run` has ended `attempts` attempts: with `REPORT`, the second
/// is the end of `write`'s own turn, after which its check holds the run.
fn attempts_ended(entries: &[Entry], run: &str, attempts: usize) -> bool {
    entries
        .iter()
        .filter(|e| matches!(&e.body, Body::AttemptEnded { run: r, .. } if r == run))
        .count()
        >= attempts
}

fn steps_started(entries: &[Entry], run: &str) -> Vec<String> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::StepStarted { run: r, step, .. } if r == run => Some(step.clone()),
            _ => None,
        })
        .collect()
}

/// Whether a gate step of `task` of `run` started.
fn gate_started(entries: &[Entry], run: &str, task: &str) -> bool {
    entries.iter().any(|e| {
        matches!(&e.body, Body::StepStarted { run: r, step, primitive, .. }
            if r == run && primitive == "gate" && step.starts_with(&format!("{task}__")))
    })
}

pub(super) fn refusal(entries: &[Entry], request: &str) -> Option<String> {
    entries.iter().find_map(|e| match &e.body {
        Body::CommandRefused {
            request_id, reason, ..
        } if request_id == request => Some(reason.clone()),
        _ => None,
    })
}

pub(super) fn accepted(entries: &[Entry], request: &str) -> bool {
    entries.iter().any(
        |e| matches!(&e.body, Body::CommandAccepted { request_id, .. } if request_id == request),
    )
}

#[tokio::test]
async fn an_edit_during_a_run_supersedes_it_and_a_continuation_runs_only_what_changed() {
    let dir = tempfile::tempdir().unwrap();
    let mut hold = Pipe::at(dir.path(), "hold.fifo");
    let (actor, sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let mut watch = Watch::of(&actor, sent);
    let id = actor.id;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, "r1", REPORT)).await.unwrap();
    let entries = watch
        .until(|_, e| {
            let run = runs_started(e);
            run.first().is_some_and(|run| attempts_ended(e, run, 2))
        })
        .await;
    let first = runs_started(&entries)[0].clone();
    // `polish` has not started: it may change, and the run is told.
    commands
        .send(edit_task(
            id,
            "r2",
            &digest(REPORT),
            "polish",
            "Shorten the draft.",
        ))
        .await
        .unwrap();
    watch.until(|_, e| accepted(e, "r2")).await;
    hold.release();
    let entries = watch
        .until(|_, e| runs_started(e).len() == 2 && run_ended(e, &runs_started(e)[1]).is_some())
        .await;
    task.abort();

    let runs = runs_started(&entries);
    assert_eq!(run_ended(&entries, &first), Some(RunConclusion::Superseded));
    assert_eq!(
        run_ended(&entries, &runs[1]),
        Some(RunConclusion::Completed)
    );
    let carried: Vec<String> = entries
        .iter()
        .find_map(|e| match &e.body {
            Body::RunContinued {
                run,
                from_run,
                carried,
            } if *run == runs[1] && *from_run == first => {
                Some(carried.iter().map(|c| c.task.clone()).collect())
            }
            _ => None,
        })
        .expect("the journal records the continuation");
    assert_eq!(carried, ["collect", "write"], "unchanged tasks, by name");
    let rerun = steps_started(&entries, &runs[1]);
    assert!(
        rerun.iter().any(|step| step.starts_with("polish")),
        "the changed task runs: {rerun:?}"
    );
    assert!(
        rerun
            .iter()
            .all(|step| step.starts_with("polish") || step == "complete"),
        "nothing of the carried tasks runs again: {rerun:?}"
    );
}

#[tokio::test]
async fn an_edit_of_a_task_the_run_started_is_refused_with_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut hold = Pipe::at(dir.path(), "hold.fifo");
    let (actor, sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let mut watch = Watch::of(&actor, sent);
    let id = actor.id;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, "r1", REPORT)).await.unwrap();
    // `write`'s gate started: `collect` completed before it, and `write`
    // runs until the test releases its gate.
    watch
        .until(|_, e| {
            runs_started(e)
                .first()
                .is_some_and(|run| gate_started(e, run, "write"))
        })
        .await;
    let current = digest(REPORT);
    commands
        .send(edit_task(
            id,
            "r2",
            &current,
            "collect",
            "Collect two facts.",
        ))
        .await
        .unwrap();
    commands
        .send(edit_task(
            id,
            "r3",
            &current,
            "write",
            "Write a long draft.",
        ))
        .await
        .unwrap();
    let entries = watch
        .until(|_, e| refusal(e, "r2").is_some() && refusal(e, "r3").is_some())
        .await;
    hold.release();
    let entries2 = watch
        .until(|_, e| run_ended(e, &runs_started(e)[0]).is_some())
        .await;
    task.abort();

    let completed = refusal(&entries, "r2").unwrap();
    assert!(completed.contains("tasks.collect"), "{completed}");
    assert!(completed.contains("completed"), "{completed}");
    let running = refusal(&entries, "r3").unwrap();
    assert!(running.contains("tasks.write"), "{running}");
    assert!(running.contains("running"), "{running}");
    assert_eq!(
        run_ended(&entries2, &runs_started(&entries2)[0]),
        Some(RunConclusion::Completed),
        "a refused edit leaves the run alone: no supersede, no second run"
    );
    assert_eq!(runs_started(&entries2).len(), 1);
}

/// A host that restarted: a new actor of session `id` on the same kept
/// records and journal, told to resume.
async fn restarted(dir: &std::path::Path, id: Uuid) -> (mpsc::Sender<SessionCommand>, Watch) {
    let (mut actor, sent, _asked) = scripted_session(dir, REPLIES).await;
    actor.id = id;
    // The journal the new actor opened while it was being built is not this
    // conversation's.
    actor.journal = None;
    let watch = Watch::of(&actor, sent);
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    tokio::spawn(actor.run(inbox));
    commands.send(SessionCommand::ResumeLoop).await.unwrap();
    (commands, watch)
}

/// Whether the host kept the run at a wait for a person.
fn waits_for_a_person(watch: &Watch) -> bool {
    watch
        .kept()
        .and_then(|run| run.checkpoint)
        .is_some_and(|checkpoint| checkpoint.state() == "WaitingForPerson")
}

/// A host that dies: nothing is journaled or kept on its way down.
async fn crash(task: tokio::task::JoinHandle<()>) {
    task.abort();
    let _ = task.await;
}

#[tokio::test]
async fn a_host_that_restarts_resumes_the_run_it_kept_under_the_same_run_id() {
    let dir = tempfile::tempdir().unwrap();
    let mut hold = Pipe::at(dir.path(), "hold.fifo");
    let (actor, sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let mut watch = Watch::of(&actor, sent);
    let id = actor.id;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, "r1", REPORT)).await.unwrap();
    // The run rests at the check of `write`, which holds it.
    let entries = watch.until(|w, _| w.kept_started("write__v0_hold")).await;
    let run = runs_started(&entries)[0].clone();
    crash(task).await;
    let store = watch.store.clone();
    assert!(
        store.unfinished_loops().contains(&id),
        "the host kept the unfinished run"
    );

    let (_commands, mut watch) = restarted(dir.path(), id).await;
    hold.release();
    let entries = watch.until(|_, e| run_ended(e, &run).is_some()).await;

    assert_eq!(run_ended(&entries, &run), Some(RunConclusion::Completed));
    assert_eq!(
        steps_started(&entries, &run)
            .iter()
            .filter(|step| step.starts_with("collect"))
            .count(),
        1,
        "a finished task is not run again"
    );
    assert!(
        !runs_started(&entries).iter().any(|other| *other != run),
        "no other run was started"
    );
    // The record is dropped once the run's end is out; wait for that write.
    watch.until(|w, _| w.kept().is_none()).await;
    assert!(store.unfinished_loops().is_empty());
}

#[tokio::test]
async fn an_outside_effect_that_a_restart_interrupted_is_not_repeated_until_a_person_resolves_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut hold = Pipe::at(dir.path(), "hold.fifo");
    let ack = Pipe::at(dir.path(), "ack.fifo");
    let (actor, sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let mut watch = Watch::of(&actor, sent);
    let id = actor.id;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, "r1", RELEASE)).await.unwrap();
    // `deploy` acted, and the host kept the run at it.
    ack.heard().await;
    let entries = watch.until(|w, _| w.kept_started("deploy")).await;
    let run = runs_started(&entries)[0].clone();
    crash(task).await;

    let (commands, mut watch) = restarted(dir.path(), id).await;
    let entries = watch.until(|w, _| waits_for_a_person(w)).await;
    let ran = std::fs::read_to_string(dir.path().join("ran.txt")).unwrap();
    assert_eq!(ran.lines().count(), 1, "the deployment was not repeated");
    assert_eq!(
        run_ended(&entries, &run),
        None,
        "the run waits for a person"
    );

    // The decision names the step the run waits at.
    let waiting_at = entries
        .iter()
        .rev()
        .find_map(|e| match &e.body {
            Body::RunProgress {
                event: HarnessEvent::Uncertain { step, .. },
                ..
            } => Some(step.clone()),
            _ => None,
        })
        .expect("the run says where it waits");
    let on_run = LoopState {
        run: Some(run.clone()),
        step: Some(waiting_at),
        ..LoopState::default()
    };
    commands
        .send(command(
            id,
            "r2",
            on_run,
            LoopAction::Resolve {
                task: "deploy".into(),
                decision: Resolution::Done,
                by: Some("ana".into()),
            },
        ))
        .await
        .unwrap();
    hold.release();
    let entries = watch.until(|_, e| run_ended(e, &run).is_some()).await;

    assert!(accepted(&entries, "r2"), "{:?}", refusal(&entries, "r2"));
    assert_eq!(run_ended(&entries, &run), Some(RunConclusion::Completed));
    let ran = std::fs::read_to_string(dir.path().join("ran.txt")).unwrap();
    assert_eq!(ran.lines().count(), 1, "done means it is not run again");
    assert!(
        steps_started(&entries, &run)
            .iter()
            .any(|step| step.starts_with("announce")),
        "the run went on after the task"
    );
}

#[tokio::test]
async fn a_run_that_waited_for_a_person_waits_again_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (actor, sent, _asked) = scripted_session(dir.path(), REPLIES).await;
    let mut watch = Watch::of(&actor, sent);
    let id = actor.id;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));

    commands.send(start(id, "r1", REVIEWED)).await.unwrap();
    let entries = watch.until(|w, _| waits_for_a_person(w)).await;
    let run = runs_started(&entries)[0].clone();
    crash(task).await;

    let (commands, mut watch) = restarted(dir.path(), id).await;
    // The command is taken after the resume, in order: the run is current
    // and has not ended, so it is still waiting.
    commands
        .send(command(
            id,
            "r2",
            LoopState {
                run: Some(run.clone()),
                ..LoopState::default()
            },
            LoopAction::Cancel,
        ))
        .await
        .unwrap();
    let entries = watch.until(|_, e| run_ended(e, &run).is_some()).await;

    assert!(accepted(&entries, "r2"), "{:?}", refusal(&entries, "r2"));
    let cancelled = entries.iter().any(|e| {
        matches!(&e.body, Body::RunEnded { run: r, outcome: Some(o), .. }
            if *r == run && o["code"] == "cancelled")
    });
    assert!(cancelled, "a run that waited ends when it is cancelled");
    assert_eq!(
        runs_started(&entries)
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        1,
        "the resumed run is the one that started: no other run id"
    );
}
