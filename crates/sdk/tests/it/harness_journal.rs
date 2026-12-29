// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a harness run given a journal records its run, step, attempt and
//! end, and its kernel session's messages. Each step's record is durable
//! before the work after it starts, so a run killed at any moment keeps every
//! entry its last checkpoint covers, and the run resumed from that checkpoint
//! continues the same journal without writing any of them again.
//!
//! Swedish Embedded AB implements solutions for keeping one durable record of
//! an agent conversation that every view is rebuilt from, for its clients. If
//! your team needs expertise in event-sourced agent records then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use serde_json::json;
use sven_model::ResponseEvent;
use sven_model_mock::{CallbackProvider, ScriptedMockProvider};
use sven_sdk::journal::{
    chat, read, AttemptOutcome, Body, ChatItem, Content, Entry, Journal, Role, Writer, MAIN_THREAD,
};
use sven_sdk::{Engine, HarnessCheckpoint, RunConclusion, RunOptions};

const GREET: &str = r#"
api_version: "2"
name: greet
inputs:
  topic: string
execution: { limits: { model_turns: 4 } }
workflow:
  - name: ask
    model_only: true
    task: "Name one word about {{ inputs.topic }}."
outputs:
  word: { type: string, value: "{{ tasks.ask.output }}" }
"#;

#[tokio::test]
async fn a_journaled_run_records_its_run_its_steps_and_its_messages() {
    let provider = Arc::new(ScriptedMockProvider::new(vec![vec![
        ResponseEvent::TextDelta("resilience".into()),
        ResponseEvent::Done,
    ]]));
    let engine = Engine::builder()
        .model_provider(provider as Arc<_>)
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();

    let mut run = engine
        .load_harness_from_str(GREET)
        .unwrap()
        .start(json!({"topic": "reliability"}))
        .unwrap()
        .with_journal(journal);
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);

    let entries = read(dir.path(), "conv").unwrap();
    let kinds: Vec<&str> = entries.iter().map(|e| e.body.kind()).collect();
    let first = |kind: &str| kinds.iter().position(|k| *k == kind);
    let (started, step, ended) = (
        first("run_started").expect("the run's start"),
        first("step_started").expect("a step's start"),
        first("run_ended").expect("the run's end"),
    );
    assert!(started < step && step < ended, "in order: {kinds:?}");
    assert!(kinds.contains(&"attempt_ended"), "{kinds:?}");
    // A step's own turns are a nested thread of the conversation
    // (SL-SPEC-014 NST-1); the main thread holds none of them.
    let step_thread = entries
        .iter()
        .find_map(|e| match &e.body {
            sven_sdk::journal::Body::ThreadOpened { thread, .. } => Some(thread.clone()),
            _ => None,
        })
        .expect("the step's thread is opened");
    let replied = |thread: &str| {
        chat(&entries, thread).iter().any(|item| {
            matches!(item,
            ChatItem::Message { role: Role::Assistant, content: Content::Inline { text }, .. }
                if text == "resilience")
        })
    };
    assert!(
        replied(&step_thread),
        "the step's reply is in its thread: {kinds:?}"
    );
    assert!(
        !replied(MAIN_THREAD),
        "and not in the main thread: {kinds:?}"
    );
}

const SWEEP: &str = r#"
api_version: "2"
name: sweep
inputs: { modules: json }
execution: { limits: { model_turns: 20 } }
workflow:
  - name: each
    for_each: { source: { input: modules }, id: name, max_items: 10 }
    task: "Work on {{ item.name }}."
success:
  work_items: { all_completed: true }
"#;

/// How many entries finished item `item` (as completed).
fn finished(entries: &[Entry], item: &str) -> usize {
    entries
        .iter()
        .filter(|e| {
            matches!(&e.body, Body::AttemptEnded { outcome: AttemptOutcome::Completed, item: Some(i), .. } if i == item)
        })
        .count()
}

/// How many entries started item `item`.
fn started(entries: &[Entry], item: &str) -> usize {
    entries
        .iter()
        .filter(|e| matches!(&e.body, Body::StepStarted { item: Some(i), .. } if i == item))
        .count()
}

/// The first checkpoint handed over, and the journal on disk at that moment.
type KeptAtCheckpoint = (HarnessCheckpoint, Vec<Entry>);

fn count(entries: &[Entry], kind: &str) -> usize {
    entries.iter().filter(|e| e.body.kind() == kind).count()
}

#[tokio::test]
async fn a_killed_run_keeps_its_record_to_its_checkpoint_and_its_resume_continues_it() {
    let engine = Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(|_| {
            vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done]
        })) as Arc<_>)
        .build()
        .unwrap();
    let harness = engine.load_harness_from_str(SWEEP).unwrap();
    let live = tempfile::tempdir().unwrap();
    // The disk as a kill right after the first checkpoint leaves it.
    let killed = tempfile::tempdir().unwrap();
    let journal = Journal::open(live.path(), "conv", Writer::host("first")).unwrap();

    let kept: Arc<Mutex<Option<KeptAtCheckpoint>>> = Arc::default();
    let (slot, from, to) = (
        Arc::clone(&kept),
        live.path().join("conv"),
        killed.path().join("conv"),
    );
    let mut run = harness
        .start(json!({"modules": [{"name": "a"}, {"name": "b"}, {"name": "c"}]}))
        .unwrap()
        .with_journal(journal)
        .on_item_checkpoint(move |handed| {
            let mut slot = slot.lock().unwrap();
            if slot.is_none() {
                std::fs::create_dir_all(&to).unwrap();
                std::fs::copy(from.join("journal.jsonl"), to.join("journal.jsonl")).unwrap();
                let on_disk = read(from.parent().unwrap(), "conv").unwrap();
                *slot = Some((handed.checkpoint, on_disk));
            }
        });
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    let (checkpoint, at_checkpoint) = kept.lock().unwrap().take().expect("a first checkpoint");
    let kinds: Vec<&str> = at_checkpoint.iter().map(|e| e.body.kind()).collect();
    assert_eq!(count(&at_checkpoint, "run_started"), 1, "{kinds:?}");
    assert_eq!(
        (started(&at_checkpoint, "a"), finished(&at_checkpoint, "a")),
        (1, 1),
        "the finished item is on disk when its checkpoint is handed over: {kinds:?}"
    );
    drop(run);

    // A new host run resumes the checkpoint on what the kill left.
    let journal = Journal::open(killed.path(), "conv", Writer::host("second")).unwrap();
    let mut resumed = harness.resume(checkpoint).unwrap().with_journal(journal);
    let outcome = resumed.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);

    let entries = read(killed.path(), "conv").unwrap();
    let kinds: Vec<&str> = entries.iter().map(|e| e.body.kind()).collect();
    for item in ["a", "b", "c"] {
        assert_eq!(
            finished(&entries, item),
            1,
            "{item} finished once: {kinds:?}"
        );
        assert_eq!(started(&entries, item), 1, "{item} started once: {kinds:?}");
    }
    assert_eq!(
        count(&entries, "run_started"),
        2,
        "started, then resumed: {kinds:?}"
    );
    assert_eq!(count(&entries, "run_ended"), 1, "{kinds:?}");
    let numbers: Vec<u64> = entries.iter().map(|e| e.seq).collect();
    assert_eq!(numbers, (1..=entries.len() as u64).collect::<Vec<_>>());
    assert!(entries.iter().any(|e| e.writer == Writer::host("second")));
}

/// `git` in `dir`, which must succeed; its trimmed output.
fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test]
async fn each_step_execution_names_the_repositories_of_its_workspace_and_their_commits() {
    let provider = Arc::new(ScriptedMockProvider::new(vec![vec![
        ResponseEvent::TextDelta("resilience".into()),
        ResponseEvent::Done,
    ]]));
    let engine = Engine::builder()
        .model_provider(provider as Arc<_>)
        .build()
        .unwrap();
    let workspace = tempfile::tempdir().unwrap();
    git(workspace.path(), &["init", "-q"]);
    git(
        workspace.path(),
        &["commit", "-q", "--allow-empty", "-m", "start"],
    );
    let head = git(workspace.path(), &["rev-parse", "HEAD"]);
    let root = workspace
        .path()
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();

    let mut run = engine
        .load_harness_from_str(GREET)
        .unwrap()
        .start(json!({"topic": "reliability"}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap()
        .with_journal(journal);
    run.execute(RunOptions::new()).await.unwrap();

    let entries = read(dir.path(), "conv").unwrap();
    let started = entries.iter().find_map(|e| match &e.body {
        Body::StepStarted { repositories, .. } => Some(repositories.clone()),
        _ => None,
    });
    let started = started.expect("a step started");
    assert_eq!(started.len(), 1, "{started:?}");
    assert_eq!(started[0].path, root);
    assert_eq!(started[0].commit_before.as_deref(), Some(head.as_str()));
    let ended = entries.iter().find_map(|e| match &e.body {
        Body::AttemptEnded { repositories, .. } => Some(repositories.clone()),
        _ => None,
    });
    let ended = ended.expect("an attempt ended");
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!(
        ended[0].access,
        sven_sdk::journal::Access::Read,
        "nothing changed"
    );
    assert_eq!(ended[0].commit_before.as_deref(), Some(head.as_str()));
    assert_eq!(ended[0].commit_after.as_deref(), Some(head.as_str()));
}

/// A model that tells when it is asked, and never answers.
struct AsksThenWaits {
    asked: Arc<tokio::sync::Notify>,
}

#[async_trait::async_trait]
impl sven_model::ModelProvider for AsksThenWaits {
    fn name(&self) -> &str {
        "asks-then-waits"
    }
    fn model_name(&self) -> &str {
        "asks-then-waits"
    }
    async fn complete(
        &self,
        _: sven_model::CompletionRequest,
    ) -> anyhow::Result<sven_model::ResponseStream> {
        self.asked.notify_one();
        Ok(Box::pin(futures::stream::pending()))
    }
}

/// A host that drops a run while it executes (it stops the loop, or its
/// conversation goes) lets go of the journal: the conversation's journal
/// opens again in the same process, which is what a host that resumes the
/// run does first.
#[tokio::test]
async fn a_run_dropped_while_it_executes_lets_go_of_its_journal() {
    let asked = Arc::new(tokio::sync::Notify::new());
    let engine = Engine::builder()
        .model_provider(Arc::new(AsksThenWaits {
            asked: Arc::clone(&asked),
        }) as Arc<_>)
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "conv", Writer::host("host")).unwrap();
    let mut run = engine
        .load_harness_from_str(GREET)
        .unwrap()
        .start(json!({"topic": "reliability"}))
        .unwrap()
        .with_journal(journal);
    let executing = tokio::spawn(async move {
        let _ = run.execute(RunOptions::new()).await;
    });
    asked.notified().await;
    executing.abort();
    let _ = executing.await;

    // Released as soon as the run's writer has written what it had; the
    // timeout only ends a run that never lets go.
    let reopened = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        loop {
            match Journal::open(dir.path(), "conv", Writer::host("again")) {
                Ok(journal) => return journal,
                Err(_) => tokio::task::yield_now().await,
            }
        }
    })
    .await;
    assert!(reopened.is_ok(), "the dropped run still holds the journal");
}
