// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Publishing a run's files to a store that keeps versions (SL-SPEC-002 ART-1,
//! ART-2): a host that has one gives the run an [`ArtifactPublisher`], and
//! every file a `publish` step names is stored and verified there before the
//! run goes on.
//!
//! The publication is made on the kernel's dispatch barrier
//! ([`super::handoff`]), so the work after the step never starts before its
//! files are versions. A file the store did not take fails the run as
//! `publish_failed`; the run's journal then holds no `artifact_published` for
//! it. The store records the publication in the journal itself, so a run with
//! a publisher writes none of its own (see `run_artifacts.rs`).
//!
//! Swedish Embedded AB implements solutions for keeping the files that
//! automated agents produce versioned and traceable for its clients. If your
//! team needs expertise in verified artifact publication then you can procure
//! our services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use serde_json::Value;
use sven_harness_runtime::{TraceRecord, RUN_STATE_FACT};
use sven_hsm::Context;
use sven_vocab::{HarnessEvent, PublishedFile, SessionEvent};

use super::artifacts::inside;
use super::run::HarnessRun;
use crate::run::CancelToken;

/// Where one published file came from: the step execution that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublishedAs<'a> {
    /// The file's workspace-relative path, the key of its versions.
    pub path: &'a str,
    /// The run.
    pub run: &'a str,
    /// The publish step.
    pub step: &'a str,
    /// How many times the run has started that step, from 1.
    pub attempt: u64,
}

/// A store of artifact versions.
#[async_trait]
pub trait ArtifactPublisher: Send + Sync {
    /// Stores the bytes of `file` as the next version of `published.path` and
    /// answers the version's id. It answers only once the store has the
    /// bytes and has checked them against their digest; a store that did not
    /// take them is an `Err`, never an id. `None` says the store keeps no
    /// versions at all (a server too old for them): the run then records
    /// the publication in its own journal, as a run without a store does.
    ///
    /// # Errors
    ///
    /// Why the file is not a version, for the person who reads the run's
    /// failure.
    async fn publish(
        &self,
        file: &Path,
        published: &PublishedAs<'_>,
    ) -> Result<Option<String>, String>;
}

/// The first publication that failed, and the token that stops the run on it.
#[derive(Clone, Default)]
pub(super) struct Failure {
    reason: Arc<Mutex<Option<(String, String)>>>,
    stopped: CancelToken,
    /// The run has taken the failure and stopped its work.
    acknowledged: CancelToken,
}

impl Failure {
    fn record(&self, step: &str, reason: String) {
        self.reason
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert((step.to_string(), reason));
        self.stopped.cancel();
    }

    fn take(&self) -> Option<(String, String)> {
        self.reason
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The failure as the run's `publish_failed` event, once, if there is one.
    pub(super) fn event(&self, run_id: &str) -> Option<SessionEvent> {
        let (step, message) = self.take()?;
        Some(SessionEvent::Harness {
            run_id: run_id.to_string(),
            event: HarnessEvent::Failed {
                step,
                code: "publish_failed".into(),
                message,
                operation: None,
            },
        })
    }

    /// The run has taken the failure: what it started is stopped.
    pub(super) fn acknowledge(&self) {
        self.acknowledged.cancel();
    }

    /// Completes once the run took the failure. The step after a failed
    /// publication is held until then, so its work never starts.
    pub(super) async fn acknowledged(&self) {
        self.acknowledged.cancelled().await;
    }

    /// Completes when a publication has failed.
    pub(super) async fn failed(&self) {
        self.stopped.cancelled().await;
    }
}

/// What a run needs to publish through its publisher.
pub(super) struct Store {
    pub publisher: Arc<dyn ArtifactPublisher>,
    pub workspace: Option<PathBuf>,
    pub run_id: String,
    pub failure: Failure,
    /// Where a publication the store does not record is recorded.
    pub journal: Option<sven_journal::Journal>,
}

impl Store {
    /// Publishes the files of every `Published` record of `records`, in
    /// order; the first file the store does not take stops the run and
    /// answers `false`. `attempts` says, per publish step, how often the run
    /// started it.
    pub(super) async fn publish(&self, records: &[TraceRecord], attempts: &Attempts) -> bool {
        for record in records {
            let TraceRecord::Published { step, files, .. } = record else {
                continue;
            };
            for file in files {
                if let Err(why) = self.publish_file(step, file, attempts.of(step)).await {
                    self.failure.record(step, why);
                    return false;
                }
            }
        }
        true
    }

    async fn publish_file(
        &self,
        step: &str,
        file: &PublishedFile,
        attempt: u64,
    ) -> Result<(), String> {
        let path = self
            .workspace
            .as_deref()
            .and_then(|root| inside(root, &file.path))
            .ok_or_else(|| format!("{} is not a file in the workspace", file.path))?;
        let published = PublishedAs {
            path: &file.path,
            run: &self.run_id,
            step,
            attempt,
        };
        let version = self
            .publisher
            .publish(&path, &published)
            .await
            .map_err(|why| format!("{}: {why}", file.path))?;
        if version.is_none() {
            self.record_locally(step, file).await;
        }
        Ok(())
    }

    /// The run's own `artifact_published`, for a store that keeps no versions.
    async fn record_locally(&self, step: &str, file: &PublishedFile) {
        let Some(journal) = self.journal.clone() else {
            return;
        };
        let body = sven_journal::Body::ArtifactPublished {
            run: Some(self.run_id.clone()),
            step: Some(step.to_string()),
            path: file.path.clone(),
            digest: file.digest.clone(),
            version: None,
        };
        let written = tokio::task::spawn_blocking(move || journal.record(body)).await;
        if !matches!(written, Ok(Ok(_))) {
            tracing::warn!("a publication was not journaled");
        }
    }
}

/// How often each step has started in a run, read from its trace.
pub(super) struct Attempts(Vec<(String, u64)>);

impl Attempts {
    pub(super) fn of_trace(ctx: &Context) -> Self {
        let mut counts: Vec<(String, u64)> = Vec::new();
        let records = ctx
            .fact(RUN_STATE_FACT)
            .and_then(|state| state.get("trace"))
            .and_then(Value::as_array);
        for record in records.into_iter().flatten() {
            if let Ok(TraceRecord::StepStarted { step, .. }) =
                serde_json::from_value::<TraceRecord>(record.clone())
            {
                match counts.iter_mut().find(|(known, _)| *known == step) {
                    Some((_, count)) => *count += 1,
                    None => counts.push((step, 1)),
                }
            }
        }
        Self(counts)
    }

    fn of(&self, step: &str) -> u64 {
        self.0
            .iter()
            .find(|(known, _)| known == step)
            .map_or(1, |(_, count)| *count)
    }
}

impl HarnessRun {
    /// Publishes the files of the run's `publish` steps through `publisher`:
    /// each is stored as a version of its path, naming this run and step, and
    /// verified before the run goes on (ART-1). A file the publisher does not
    /// take ends the run as failed with `publish_failed`.
    ///
    /// The publisher records the publication in the journal; a journaled run
    /// with one writes no `artifact_published` entry of its own, unless the
    /// publisher says it keeps no versions.
    #[must_use]
    pub fn with_artifact_publisher(mut self, publisher: Arc<dyn ArtifactPublisher>) -> Self {
        self.artifact_publisher = Some(publisher);
        self
    }
}
