// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! One run of a conversation's loop on this host: a harness run
//! (`sven-sdk`) of one revision, journaled on its thread of the
//! conversation's journal, its harness events forwarded on the event stream,
//! and the step execution it is at kept for stale-safe steering.
//!
//! Pausing suspends the run where it next rests and keeps its checkpoint
//! (the step it interrupted runs again from its start on resume); resuming
//! continues the checkpoint under the same run id; cancelling ends it.

use std::sync::{Arc, Mutex, PoisonError};

use sven_control::ControlEvent;
use sven_journal::{Body, EventFold, Journal, RunConclusion};
use sven_sdk::{CancelToken, Harness, HarnessCheckpoint, HarnessRun, HarnessSteering, RunOptions};
use sven_vocab::{HarnessEvent, SessionEvent};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::upload::Upload;

/// Where a run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    Running,
    /// Suspended with its checkpoint: not ended (RUN-1).
    Paused,
    Ended,
}

#[derive(Debug)]
struct Shared {
    status: Status,
    /// The step execution and attempt running.
    position: Option<(String, u64)>,
    /// The person gate the run waits at.
    waiting: Option<String>,
    checkpoint: Option<HarnessCheckpoint>,
}

/// Where a run's events and journal marks go.
#[derive(Clone)]
pub(super) struct Forward {
    pub(super) session_id: Uuid,
    pub(super) uploads: mpsc::Sender<Upload>,
    /// The session is in use while the run has not ended.
    pub(super) activity: Arc<super::router::Activity>,
    /// The conversation's artifact versions on its server: the run's files
    /// are published to it and its artifact inputs resolved through it.
    pub(super) versions: Arc<super::versions::ServerVersions>,
}

/// One run of a loop revision.
pub(super) struct LoopRun {
    id: String,
    harness: Harness,
    journal: Journal,
    forward: Forward,
    workspace: std::path::PathBuf,
    shared: Arc<Mutex<Shared>>,
    cancel: CancelToken,
    suspend: CancelToken,
    steering: HarnessSteering,
    /// Told each time a run's task has settled its status.
    settled: Arc<tokio::sync::Notify>,
}

impl LoopRun {
    /// Starts `harness` on `inputs` in `workspace`, journaled to `journal`.
    ///
    /// # Errors
    ///
    /// The inputs do not fit the plan, or the workspace cannot be used.
    pub(super) fn start(
        harness: Harness,
        inputs: serde_json::Value,
        workspace: &std::path::Path,
        journal: Journal,
        forward: Forward,
    ) -> anyhow::Result<Self> {
        announce_appends(&journal, &forward);
        let run = harness
            .start(inputs)?
            .in_workspace(workspace)?
            .with_journal(journal.clone())
            .with_artifact_publisher(forward.versions.clone())
            .with_artifact_resolver(forward.versions.clone());
        let mut this = Self {
            id: run.run_id().to_string(),
            harness,
            journal,
            forward,
            workspace: workspace.to_path_buf(),
            shared: Arc::new(Mutex::new(Shared {
                status: Status::Running,
                position: None,
                waiting: None,
                checkpoint: None,
            })),
            cancel: CancelToken::new(),
            suspend: CancelToken::new(),
            steering: HarnessSteering::default(),
            settled: Arc::default(),
        };
        this.drive(run);
        Ok(this)
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn status(&self) -> Status {
        self.shared().status
    }

    /// Waits, when the journal already records the run's end, for its task
    /// to settle the status: a command that follows the end it read finds
    /// the run ended, never still running.
    pub(super) async fn settle(&self) {
        loop {
            let settled = self.settled.notified();
            tokio::pin!(settled);
            settled.as_mut().enable();
            if self.status() != Status::Running || !self.journal_ended().await {
                return;
            }
            settled.await;
        }
    }

    /// Whether the journal records this run's end after its last start.
    async fn journal_ended(&self) -> bool {
        let (journal, id) = (self.journal.clone(), self.id.clone());
        tokio::task::spawn_blocking(move || {
            let entries = journal.entries().unwrap_or_default();
            let mut ended = false;
            for entry in entries {
                match entry.body {
                    Body::RunStarted { run, .. } if run == id => ended = false,
                    Body::RunEnded { run, .. } if run == id => ended = true,
                    _ => {}
                }
            }
            ended
        })
        .await
        .unwrap_or(false)
    }

    /// The step execution and attempt running, while it runs.
    pub(super) fn position(&self) -> Option<(String, u64)> {
        let shared = self.shared();
        (shared.status == Status::Running)
            .then(|| shared.position.clone())
            .flatten()
    }

    /// Runs `run` to its end on a task of its own.
    fn drive(&mut self, mut run: HarnessRun) {
        self.steering = run.steering();
        self.suspend = CancelToken::new();
        self.forward.activity.set_loop_active(true);
        let events = run.events();
        tokio::spawn(follow(
            events,
            Arc::clone(&self.shared),
            self.forward.clone(),
            self.journal.thread(),
        ));
        let (shared, journal, forward) = (
            Arc::clone(&self.shared),
            self.journal.clone(),
            self.forward.clone(),
        );
        let options = RunOptions::new()
            .cancel(self.cancel.clone())
            .suspend_on(self.suspend.clone());
        let suspend = self.suspend.clone();
        let settled = Arc::clone(&self.settled);
        tokio::spawn(async move {
            let outcome = run.execute(options).await;
            let checkpoint = run.checkpoint();
            let paused = suspend.is_cancelled() && checkpoint.is_some();
            let ending = match &outcome {
                Err(e) => Some((
                    RunConclusion::Failed,
                    format!("the run did not execute: {e}"),
                )),
                // A suspension is no end the run's trace records: the host
                // records it, resumable from its checkpoint.
                Ok(_) if paused => Some((RunConclusion::Stopped, "paused".to_string())),
                Ok(_) => None,
            };
            {
                let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
                shared.position = None;
                shared.waiting = None;
                if paused {
                    shared.status = Status::Paused;
                    shared.checkpoint = checkpoint;
                } else {
                    shared.status = Status::Ended;
                    forward.activity.set_loop_active(false);
                }
            }
            if let Some((conclusion, reason)) = ending {
                let run_id = run.run_id().to_string();
                let written = tokio::task::spawn_blocking(move || {
                    journal.record(Body::RunEnded {
                        run: run_id,
                        conclusion,
                        outcome: None,
                        reason: Some(reason),
                    })
                })
                .await;
                if !matches!(written, Ok(Ok(_))) {
                    tracing::warn!("a loop run's end was not journaled");
                }
            }
            settled.notify_waiters();
            let _ = forward
                .uploads
                .send(Upload::Journal(forward.session_id))
                .await;
        });
    }

    /// Suspends the run where it next rests.
    pub(super) fn pause(&self) {
        self.suspend.cancel();
    }

    /// Continues a paused run from its checkpoint.
    ///
    /// # Errors
    ///
    /// The checkpoint no longer matches the revision, or the workspace
    /// cannot be used.
    pub(super) fn resume(&mut self) -> anyhow::Result<()> {
        let checkpoint = self
            .shared()
            .checkpoint
            .take()
            .ok_or_else(|| anyhow::anyhow!("the run kept no checkpoint"))?;
        let run = self
            .harness
            .resume(checkpoint)?
            .in_workspace(&self.workspace)?
            .with_journal(self.journal.clone())
            .with_artifact_publisher(self.forward.versions.clone())
            .with_artifact_resolver(self.forward.versions.clone());
        self.shared().status = Status::Running;
        self.drive(run);
        Ok(())
    }

    /// Ends the run as cancelled: a running one at once, a paused one
    /// without running again.
    pub(super) async fn cancel(&self) {
        let paused = {
            let mut shared = self.shared();
            let paused = shared.status == Status::Paused;
            if paused {
                shared.status = Status::Ended;
                shared.checkpoint = None;
            }
            paused
        };
        if !paused {
            self.cancel.cancel();
            return;
        }
        self.forward.activity.set_loop_active(false);
        let (journal, run) = (self.journal.clone(), self.id.clone());
        let written = tokio::task::spawn_blocking(move || {
            journal.record(Body::RunEnded {
                run,
                conclusion: RunConclusion::Cancelled,
                outcome: None,
                reason: Some("cancelled while paused".into()),
            })
        })
        .await;
        if !matches!(written, Ok(Ok(_))) {
            tracing::warn!("a paused loop run's cancellation was not journaled");
        }
        let _ = self
            .forward
            .uploads
            .send(Upload::Journal(self.forward.session_id))
            .await;
    }

    /// Hands `text` to the running step's next model turn.
    pub(super) fn steer(&self, text: &str) -> bool {
        self.steering.steer(text)
    }

    /// The person gate the run waits at, while it runs.
    pub(super) fn waiting_gate(&self) -> Option<String> {
        let shared = self.shared();
        (shared.status == Status::Running)
            .then(|| shared.waiting.clone())
            .flatten()
    }

    /// Hands a person's answer at `gate` to the run.
    pub(super) fn answer(&self, gate: &str, answer: &sven_vocab::PersonAnswer) -> bool {
        self.steering.answer(gate, answer)
    }

    /// Hands a person's control of the goal of step execution `step` (a
    /// compiled step id) to the run: the goal of the task the step belongs
    /// to, as the plan's source map names it. `false` for a step of no task.
    pub(super) fn goal(
        &self,
        step: &str,
        control: &sven_vocab::GoalControl,
        by: Option<&str>,
    ) -> bool {
        let task = self
            .harness
            .plan()
            .source_map
            .get(step)
            .and_then(|origin| origin.task.as_deref());
        task.is_some_and(|task| self.steering.goal(task, control, by))
    }
}

/// Has the uploader told of every append to `journal`, the run's own too:
/// the run journals its trace on its own task, possibly after the event that
/// told of it, so the event's notice alone can precede the entry. The task
/// ends when the journal, which holds the sending side, is dropped.
fn announce_appends(journal: &Journal, forward: &Forward) {
    let (appended, mut told) = mpsc::unbounded_channel::<()>();
    journal.on_appended(move || {
        let _ = appended.send(());
    });
    let (uploads, session_id) = (forward.uploads.clone(), forward.session_id);
    tokio::spawn(async move {
        while told.recv().await.is_some() {
            // One notice covers the appends made meanwhile.
            while told.try_recv().is_ok() {}
            if uploads.send(Upload::Journal(session_id)).await.is_err() {
                return;
            }
        }
    });
}

/// Follows a run's events: keeps the step execution it is at (as the
/// journal names it, through the same fold), forwards its harness events on
/// the event stream, and has its journal uploaded at each.
async fn follow(
    mut events: tokio::sync::broadcast::Receiver<SessionEvent>,
    shared: Arc<Mutex<Shared>>,
    forward: Forward,
    thread: String,
) {
    let mut fold = EventFold::default();
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        let SessionEvent::Harness { event: harness, .. } = &event else {
            continue;
        };
        {
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            match harness {
                HarnessEvent::PersonAsked { gate, .. } => shared.waiting = Some(gate.clone()),
                HarnessEvent::PersonAnswered { .. } => shared.waiting = None,
                _ => {}
            }
        }
        for folded in fold.observe(&event, &thread) {
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            match folded.body {
                Body::StepStarted { step, attempt, .. } => {
                    shared.position = Some((step, attempt.unwrap_or(1)));
                }
                Body::AttemptEnded { step, .. }
                    if shared.position.as_ref().is_some_and(|(at, _)| *at == step) =>
                {
                    shared.position = None;
                }
                _ => {}
            }
        }
        let session_id = forward.session_id;
        let _ = forward
            .uploads
            .send(Upload::Event(Box::new(ControlEvent::Session {
                session_id,
                event,
                answer_id: None,
            })))
            .await;
        let _ = forward.uploads.send(Upload::Journal(session_id)).await;
    }
}
