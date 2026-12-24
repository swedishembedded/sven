// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a harness run hands its host and requires of it: a checkpoint at
//! each finished `for_each` item, each finished task's published files with
//! a checkpoint taken right after, and, before a fresh run starts, the files
//! its `file` inputs name.
//!
//! Checkpoints and publications are handed over on the kernel's dispatch
//! barrier: the transition that recorded them holds its effects until the
//! host's sink has returned, so what the host keeps there is kept before the
//! work after it starts, and a run killed at any moment resumes no earlier
//! than the last item or task it handed over.
//!
//! Swedish Embedded AB implements solutions for handing finished work from
//! an automated run to the system around it for its clients. If your team
//! needs expertise in resumable agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use serde_json::Value;
use sven_bootstrap::{BarrierWait, DispatchBarrier};
use sven_harness_runtime::{TraceRecord, RUN_STATE_FACT};
use sven_harness_spec::HarnessPlan;
use sven_hsm::{Context, Snapshot};

use super::run_support::{checkpoint_at, finished_item};
use super::HarnessCheckpoint;
use crate::error::CallError;

/// A finished task's files, handed to the host with a checkpoint taken right
/// after: keep both together and a run killed later resumes past the task,
/// with the files it left.
#[derive(Clone, Debug)]
pub struct Publication {
    /// The publish step.
    pub step: String,
    /// The task whose files these are.
    pub task: String,
    /// Each file's workspace-relative path and digest.
    pub files: Vec<sven_vocab::PublishedFile>,
    /// The run as it rests after the publication.
    pub checkpoint: HarnessCheckpoint,
}

pub(super) type PublicationSink = Arc<dyn Fn(Publication) + Send + Sync>;

/// The checkpoint of a run at the dispatch that finished an item of a
/// `for_each`: keep it and a run killed later resumes at the item after it,
/// never working on this one again.
#[derive(Clone, Debug)]
pub struct ItemCheckpoint {
    /// The authored task the loop belongs to.
    pub task: String,
    /// The finished item's id.
    pub item: String,
    /// The run as it stands once the item finished.
    pub checkpoint: HarnessCheckpoint,
}

/// Receives the checkpoint a host asked for at each finished work item.
pub(super) type ItemCheckpointSink = Arc<dyn Fn(ItemCheckpoint) + Send + Sync>;

/// Receives the run as it rests at each step boundary.
pub(super) type StepCheckpointSink = Arc<dyn Fn(HarnessCheckpoint) + Send + Sync>;

/// The sinks a host keeps a run's progress with, and the run they are for.
pub(super) struct Keepers {
    pub plan: Arc<HarnessPlan>,
    pub run_id: String,
    pub item_checkpoint: Option<ItemCheckpointSink>,
    pub publication: Option<PublicationSink>,
    /// Where the published files are stored as versions, when the host has
    /// such a store (`artifact_store.rs`).
    pub store: Option<Arc<super::artifact_store::Store>>,
    pub step_checkpoint: Option<StepCheckpointSink>,
    /// What the run has spent, carried by every checkpoint handed over.
    pub spent: Arc<std::sync::atomic::AtomicU64>,
}

impl Keepers {
    /// The barrier that hands the sinks what each transition recorded,
    /// before the transition's effects run; `None` when no sink is set.
    /// `seen` trace records are already the host's (a resumed run's).
    pub fn barrier(self, seen: usize) -> Option<DispatchBarrier> {
        if self.item_checkpoint.is_none()
            && self.publication.is_none()
            && self.store.is_none()
            && self.step_checkpoint.is_none()
        {
            return None;
        }
        let keepers = Arc::new(self);
        let seen = AtomicUsize::new(seen);
        Some(Arc::new(move |state: &str, ctx: &Context| {
            let trace = ctx.fact(RUN_STATE_FACT)?.get("trace")?.as_array()?;
            let new = trace.get(seen.swap(trace.len(), Ordering::Relaxed)..)?;
            Arc::clone(&keepers).hand_over(new, state, ctx)
        }))
    }

    /// What the host is handed for the trace records `new` a transition to
    /// `state` added, if anything.
    fn hand_over(
        self: Arc<Self>,
        new: &[Value],
        state: &str,
        ctx: &Context,
    ) -> Option<BarrierWait> {
        let records: Vec<TraceRecord> = new
            .iter()
            .filter_map(|record| serde_json::from_value(record.clone()).ok())
            .collect();
        // One checkpoint covers every item the transition finished; it
        // names the last of them.
        let finished = self
            .item_checkpoint
            .as_ref()
            .and_then(|_| records.iter().rev().find_map(finished_item))
            .map(|(step, item)| (self.task_of(step), item.to_string()));
        let published = (self.publication.is_some() || self.store.is_some())
            && records
                .iter()
                .any(|r| matches!(r, TraceRecord::Published { .. }));
        // A step began or finished, or the run came to rest waiting for a
        // person: a point a killed run resumes from.
        let at_boundary = self.step_checkpoint.is_some()
            && (state == "WaitingForPerson"
                || records.iter().any(|r| {
                    matches!(
                        r,
                        TraceRecord::StepStarted { .. }
                            | TraceRecord::StepCompleted { .. }
                            | TraceRecord::Uncertain { .. }
                            | TraceRecord::Superseded { .. }
                    )
                }));
        if finished.is_none() && !published && !at_boundary {
            return None;
        }
        let snapshot = Snapshot {
            state: state.to_string(),
            context: ctx.clone(),
        };
        let attempts = self
            .store
            .as_ref()
            .map(|_| super::artifact_store::Attempts::of_trace(ctx));
        // The sinks are the host's and may block (a durable write): they run
        // off the runtime's threads while the transition's effects wait.
        Some(Box::pin(async move {
            // Versions first: a file the store did not take stops the run
            // before any host sink keeps the publication as done.
            if let (Some(store), Some(attempts)) = (&self.store, &attempts) {
                if !store.publish(&records, attempts).await {
                    store.failure.acknowledged().await;
                    return;
                }
            }
            let handed = tokio::task::spawn_blocking(move || {
                let checkpoint = || {
                    checkpoint_at(
                        snapshot.clone(),
                        &self.plan.digest,
                        &self.run_id,
                        self.spent.load(Ordering::SeqCst),
                    )
                };
                if let (Some((task, item)), Some(sink)) = (finished, &self.item_checkpoint) {
                    sink(ItemCheckpoint {
                        task,
                        item,
                        checkpoint: checkpoint(),
                    });
                }
                if let (true, Some(sink)) = (at_boundary, &self.step_checkpoint) {
                    sink(checkpoint());
                }
                if let (true, Some(sink)) = (published, &self.publication) {
                    for record in records {
                        if let TraceRecord::Published { step, task, files } = record {
                            sink(Publication {
                                step,
                                task,
                                files,
                                checkpoint: checkpoint(),
                            });
                        }
                    }
                }
            })
            .await;
            // A sink that panicked is the host's failure, not one to drop.
            if let Err(failed) = handed {
                if failed.is_panic() {
                    std::panic::resume_unwind(failed.into_panic());
                }
            }
        }))
    }

    /// The authored task of the loop step `step`; the step itself for a
    /// plan without a source map.
    fn task_of(&self, step: &str) -> String {
        self.plan
            .source_map
            .get(step)
            .and_then(|source| source.task.clone())
            .unwrap_or_else(|| step.to_string())
    }
}

/// A fresh run's `file` inputs must name files that are in its workspace
/// before anything starts: the host lays the tree out, the harness reads it.
pub(super) fn check_input_files(
    plan: &sven_harness_spec::HarnessPlan,
    inputs: &Value,
    root: Option<&std::path::Path>,
) -> Result<(), CallError> {
    let Some(declared) = &plan.inputs else {
        return Ok(());
    };
    let mut problems = Vec::new();
    for (name, input) in declared {
        if input.ty != sven_harness_spec::IOType::File {
            continue;
        }
        let Some(path) = inputs.get(name).and_then(Value::as_str) else {
            continue;
        };
        let Some(root) = root else {
            problems.push(format!(
                "`{name}` names a file, but the run has no workspace"
            ));
            continue;
        };
        let inside = root
            .join(path)
            .canonicalize()
            .ok()
            .filter(|real| root.canonicalize().is_ok_and(|r| real.starts_with(r)));
        match inside {
            Some(real) if real.is_file() => {}
            Some(_) => problems.push(format!("`{name}`: {path} is not a file")),
            None => problems.push(format!("`{name}`: {path} is not a file in the workspace")),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CallError::Precondition(problems.join("; ")))
    }
}

impl super::HarnessRun {
    /// Hands `sink` a checkpoint each time an item of a `for_each`
    /// finishes, so a host can keep the latest one durable: a run killed
    /// without warning then resumes at the item it was on
    /// ([`super::Harness::resume`]) and never repeats a finished one. The
    /// checkpoint is taken at the step that finishes the item, which may
    /// already start the next one; the run holds that step's work (the next
    /// model call) until `sink` has returned, so what `sink` writes is kept
    /// before anything after it.
    #[must_use]
    pub fn on_item_checkpoint(
        mut self,
        sink: impl Fn(ItemCheckpoint) + Send + Sync + 'static,
    ) -> Self {
        self.item_checkpoint = Some(Arc::new(sink));
        self
    }

    /// Hands `sink` every publication of a task that names `publish:`, with
    /// a checkpoint of the run as it rests after it. A host that keeps the
    /// files and the checkpoint together resumes a killed run past every
    /// task it published, and can replace a published file before resuming:
    /// the tasks after it then read the replacement. As with
    /// [`Self::on_item_checkpoint`], the run goes on once `sink` returns.
    #[must_use]
    pub fn on_publish(mut self, sink: impl Fn(Publication) + Send + Sync + 'static) -> Self {
        self.publication = Some(Arc::new(sink));
        self
    }

    /// Hands `sink` the run as it rests at every step boundary: a step
    /// began or finished, a task became uncertain, the run waits for a
    /// person or ended superseded. A host that keeps the latest one resumes
    /// a killed run from there (a step that was running starts again from
    /// its start), and a run that waited for a person waits again. As with
    /// [`Self::on_item_checkpoint`], the run goes on once `sink` returns.
    #[must_use]
    pub fn on_checkpoint(
        mut self,
        sink: impl Fn(HarnessCheckpoint) + Send + Sync + 'static,
    ) -> Self {
        self.step_checkpoint = Some(Arc::new(sink));
        self
    }
}
