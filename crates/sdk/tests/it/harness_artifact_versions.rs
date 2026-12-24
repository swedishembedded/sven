// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec: a run whose host keeps artifact versions publishes each file of a
//! `publish` step through it before going on, naming the path, run and step,
//! and writes no `artifact_published` of its own (the store records it); a
//! store that keeps no versions leaves the record to the run; a file the
//! store does not take ends the run as `publish_failed`; and the versions a
//! step read as inputs are on its journal entries.
//!
//! Swedish Embedded AB implements solutions for tracing which versions of
//! which files each step of an automated run used and made, for its clients.
//! If your team needs expertise in traceable agent inputs and outputs then
//! you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::json;
use sha2::{Digest, Sha256};
use sven_model::ResponseEvent;
use sven_model_mock::{CallbackProvider, FailingMockProvider};
use sven_sdk::journal::{read, Body, Entry, Journal, Writer};
use sven_sdk::{
    ArtifactDirectory, ArtifactPublisher, Engine, PublishedAs, RunConclusion, RunOptions,
};

const DESIGN: &str = r#"
api_version: "2"
name: design
execution: { limits: { model_turns: 10 } }
workflow:
  - name: model
    task: "Model the part."
    publish: [part.step]
  - name: review
    task: "Review part.step."
    publish: [part.step]
"#;

const CONVERT: &str = r#"
api_version: "2"
name: convert
inputs: { drawing: artifact }
execution: { limits: { model_turns: 1 } }
workflow:
  - name: copy
    command:
      run: cp "$DRAWING" out.txt
      env: { DRAWING: "{{ inputs.drawing.path }}" }
"#;

/// What a store was asked for: path, run, step, attempt.
type Asked = (String, String, String, u64);

/// A store that answers `answer` for every file.
struct Store {
    answer: Result<Option<String>, String>,
    asked: Mutex<Vec<Asked>>,
}

impl Store {
    fn new(answer: Result<Option<String>, String>) -> Arc<Self> {
        Arc::new(Self {
            answer,
            asked: Mutex::default(),
        })
    }
}

#[async_trait]
impl ArtifactPublisher for Store {
    async fn publish(
        &self,
        file: &Path,
        published: &PublishedAs<'_>,
    ) -> Result<Option<String>, String> {
        assert!(file.is_file(), "{}", file.display());
        self.asked.lock().unwrap().push((
            published.path.into(),
            published.run.into(),
            published.step.into(),
            published.attempt,
        ));
        self.answer.clone()
    }
}

struct Run {
    entries: Vec<Entry>,
    conclusion: RunConclusion,
    requests: usize,
    run_id: String,
}

async fn publish_through(store: Arc<Store>) -> Run {
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    let engine = Engine::builder()
        .model_provider(Arc::new(CallbackProvider::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            vec![ResponseEvent::TextDelta("done".into()), ResponseEvent::Done]
        })) as Arc<_>)
        .build()
        .unwrap();
    let workspace = tempfile::tempdir().unwrap();
    std::fs::write(workspace.path().join("part.step"), "v1").unwrap();
    let journals = tempfile::tempdir().unwrap();
    let journal = Journal::open(journals.path(), "conv", Writer::host("host")).unwrap();
    let mut run = engine
        .load_harness_from_str(DESIGN)
        .unwrap()
        .start(json!({}))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap()
        .with_journal(journal)
        .with_artifact_publisher(store);
    let run_id = run.run_id().to_string();
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    Run {
        entries: read(journals.path(), "conv").unwrap(),
        conclusion: outcome.conclusion,
        requests: requests.load(Ordering::SeqCst),
        run_id,
    }
}

fn published(entries: &[Entry]) -> usize {
    entries
        .iter()
        .filter(|e| matches!(e.body, Body::ArtifactPublished { .. }))
        .count()
}

#[tokio::test]
async fn a_published_file_is_a_version_the_store_records_so_the_run_writes_no_entry() {
    let store = Store::new(Ok(Some("v-1".into())));
    let run = publish_through(Arc::clone(&store)).await;
    assert_eq!(run.conclusion, RunConclusion::Success);
    let asked = store.asked.lock().unwrap().clone();
    assert_eq!(asked.len(), 2, "one per publishing task: {asked:?}");
    assert!(asked
        .iter()
        .all(|(path, id, step, attempt)| path == "part.step"
            && *id == run.run_id
            && !step.is_empty()
            && *attempt == 1));
    assert_eq!(
        published(&run.entries),
        0,
        "the store's entry is the only one"
    );
}

#[tokio::test]
async fn a_store_without_versions_leaves_the_record_to_the_run() {
    let run = publish_through(Store::new(Ok(None))).await;
    assert_eq!(run.conclusion, RunConclusion::Success);
    assert_eq!(published(&run.entries), 2, "one per publishing task");
}

#[tokio::test]
async fn a_file_the_store_does_not_take_ends_the_run_as_publish_failed() {
    let run = publish_through(Store::new(Err("the store is full".into()))).await;
    assert_ne!(run.conclusion, RunConclusion::Success);
    assert_eq!(
        run.requests, 1,
        "the task after the failed publication never ran"
    );
    assert_eq!(published(&run.entries), 0, "a failed upload is no file");
    let reason = run.entries.iter().find_map(|e| match &e.body {
        Body::RunEnded { reason, .. } => reason.clone(),
        _ => None,
    });
    let reason = reason.expect("the run's end is journaled");
    assert!(
        reason.starts_with("publish_failed:") && reason.contains("the store is full"),
        "{reason}"
    );
}

#[tokio::test]
async fn the_versions_a_step_read_are_on_its_journal_entries() {
    let store = tempfile::tempdir().unwrap();
    std::fs::write(store.path().join("drawing-7"), b"lines").unwrap();
    let digest = format!("sha256:{:x}", Sha256::digest(b"lines"));
    let workspace = tempfile::tempdir().unwrap();
    let journals = tempfile::tempdir().unwrap();
    let journal = Journal::open(journals.path(), "conv", Writer::host("host")).unwrap();
    let engine = Engine::builder()
        .model_provider(Arc::new(FailingMockProvider::new("no model turn")) as Arc<_>)
        .build()
        .unwrap();
    let mut run = engine
        .load_harness_from_str(CONVERT)
        .unwrap()
        .start(json!({ "drawing": { "id": "drawing-7", "digest": digest } }))
        .unwrap()
        .in_workspace(workspace.path())
        .unwrap()
        .with_journal(journal)
        .with_artifact_resolver(Arc::new(ArtifactDirectory::new(store.path())));
    let outcome = run.execute(RunOptions::new()).await.unwrap();
    assert_eq!(outcome.conclusion, RunConclusion::Success);
    let entries = read(journals.path(), "conv").unwrap();
    let used: Vec<_> = entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::StepStarted { artifacts_used, .. }
            | Body::AttemptEnded { artifacts_used, .. } => Some(artifacts_used.clone()),
            _ => None,
        })
        .filter(|used| !used.is_empty())
        .collect();
    assert!(!used.is_empty(), "the step that read the input names it");
    for used in used {
        assert_eq!(used.len(), 1);
        assert_eq!(
            (
                used[0].input.as_str(),
                used[0].version.as_str(),
                used[0].digest.as_str()
            ),
            ("drawing", "drawing-7", digest.as_str())
        );
    }
}
