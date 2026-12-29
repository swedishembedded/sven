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
//! continues the checkpoint under the same run id; cancelling ends it. A run
//! told that its loop changed ends superseded and hands what it left to the
//! session, which starts the run that continues it. Every step boundary the
//! run reaches is kept (`loop_keep`), so a host that restarts resumes it.

use std::sync::{Arc, Mutex, PoisonError};

use sven_control::ControlEvent;
use sven_journal::{Body, EventFold, Journal, RunConclusion};
use sven_sdk::harness_plan::HarnessBundle;
use sven_sdk::{
    CancelToken, Harness, HarnessCheckpoint, HarnessRun, HarnessSteering, RunOptions, TokenPrices,
};
use sven_vocab::{HarnessEvent, SessionEvent};
use tokio::sync::mpsc;
use uuid::Uuid;

pub(super) mod keep;
mod records;

use self::keep::Keeper;
use super::journaling::announce_appends;
use super::upload::Upload;
use crate::sessions::KeptRun;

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
    /// The item of a repeated step the running step execution runs.
    item: Option<String>,
    /// The person gate the run waits at.
    waiting: Option<String>,
    /// The version of the subject the waiting gate reviews, when it names one.
    waiting_subject: Option<String>,
    checkpoint: Option<HarnessCheckpoint>,
    /// The run rests Blocked: a step waits for a person's decision.
    blocked: bool,
    /// Where the run last rested, kept after it ended so that a step can be
    /// run again from it (RER-6).
    last_checkpoint: Option<HarnessCheckpoint>,
    /// The loop changed and the run has not taken the news yet: told as
    /// soon as it executes.
    supersede_wanted: bool,
}

/// A run that ended superseded and what it left, for the session to start
/// the run that continues it.
pub(super) struct Superseded {
    pub(super) run: String,
    pub(super) checkpoint: Option<HarnessCheckpoint>,
}

/// Where a run's events and journal marks go.
#[derive(Clone)]
pub(super) struct Forward {
    pub(super) session_id: Uuid,
    pub(super) uploads: mpsc::Sender<Upload>,
    /// The session is in use while the run has not ended.
    pub(super) activity: Arc<super::router::Activity>,
    /// The conversation's artifact versions on its server: the run's files
    /// are published to it and its artifact inputs resolved through it. A
    /// conversation that has no server keeps its files where they are.
    pub(super) versions: Option<Arc<super::versions::ServerVersions>>,
    /// Told when a run ended superseded.
    pub(super) superseded: mpsc::UnboundedSender<Superseded>,
    /// The session's calls waiting for the server's decision and where a
    /// call's request goes (the host's uploader): a step's calls wait there
    /// too, and the server's `approve_tool` and `deny_tool` answer them as
    /// they answer a turn's. Without a server a step's calls are asked of
    /// nobody.
    pub(super) approvals: Option<(
        crate::approvals::PendingApprovals,
        mpsc::Sender<ControlEvent>,
    )>,
    /// Where the run's records are kept with the server, when there is one.
    pub(super) journals: Option<super::journals::SharedJournals>,
    /// Where the run gets the turns of its `conversation` steps.
    pub(super) turns: super::loop_turns::TurnSource,
}

/// What a run is of and where it is kept.
pub(super) struct RunContext {
    pub(super) workspace: std::path::PathBuf,
    pub(super) journal: Journal,
    pub(super) forward: Forward,
    pub(super) keeper: Keeper,
    /// What the run's model calls cost when its provider reports none, for
    /// the loop's `execution.limits.cost_usd`.
    pub(super) token_prices: Option<TokenPrices>,
}

/// One run of a loop revision.
pub(super) struct LoopRun {
    id: String,
    harness: Harness,
    /// The revision `harness` was loaded from.
    revision: HarnessBundle,
    /// The runs this one continued, oldest first.
    earlier_runs: Vec<String>,
    journal: Journal,
    forward: Forward,
    workspace: std::path::PathBuf,
    keeper: Keeper,
    token_prices: Option<TokenPrices>,
    shared: Arc<Mutex<Shared>>,
    cancel: CancelToken,
    suspend: CancelToken,
    steering: HarnessSteering,
    /// Told each time a run's task has settled its status.
    settled: Arc<tokio::sync::Notify>,
    /// The tasks that drive and follow the run: a run whose session is
    /// dropped does not go on unseen.
    tasks: Vec<tokio::task::AbortHandle>,
}

impl Drop for LoopRun {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl LoopRun {
    /// Runs `run` of `harness` (of `revision`), kept as `kept`, in the
    /// context's workspace, journaled and forwarded. The run is a fresh
    /// start, a continuation or a resume: the caller made it.
    ///
    /// # Errors
    ///
    /// The workspace cannot be used.
    pub(super) fn launch(
        harness: Harness,
        revision: HarnessBundle,
        run: HarnessRun,
        kept: KeptRun,
        context: RunContext,
    ) -> anyhow::Result<Self> {
        announce_appends(
            &context.journal,
            context.forward.uploads.clone(),
            context.forward.session_id,
        );
        let mut this = Self::unstarted(harness, revision, &kept, context, Status::Running);
        let run = this.prepared(run)?;
        this.keeper.began(kept);
        this.drive(run);
        Ok(this)
    }

    /// A run that was paused when its host stopped: paused again, with its
    /// checkpoint, until a person resumes it.
    pub(super) fn paused(
        harness: Harness,
        revision: HarnessBundle,
        kept: &KeptRun,
        checkpoint: HarnessCheckpoint,
        context: RunContext,
    ) -> Self {
        announce_appends(
            &context.journal,
            context.forward.uploads.clone(),
            context.forward.session_id,
        );
        let this = Self::unstarted(harness, revision, kept, context, Status::Paused);
        this.shared().checkpoint = Some(checkpoint);
        this.forward.activity.set_loop_active(true);
        this
    }

    fn unstarted(
        harness: Harness,
        revision: HarnessBundle,
        kept: &KeptRun,
        context: RunContext,
        status: Status,
    ) -> Self {
        Self {
            id: kept.id.clone(),
            harness,
            revision,
            earlier_runs: kept.earlier_runs.clone(),
            journal: context.journal,
            forward: context.forward,
            workspace: context.workspace,
            keeper: context.keeper,
            token_prices: context.token_prices,
            shared: Arc::new(Mutex::new(Shared {
                status,
                position: None,
                item: None,
                waiting: None,
                waiting_subject: None,
                checkpoint: None,
                blocked: false,
                last_checkpoint: None,
                supersede_wanted: false,
            })),
            cancel: CancelToken::new(),
            suspend: CancelToken::new(),
            steering: HarnessSteering::default(),
            settled: Arc::default(),
            tasks: Vec::new(),
        }
    }

    /// `run` in this run's workspace, journaled, kept at every step
    /// boundary, and asking the server about its step agents' calls.
    fn prepared(&self, run: HarnessRun) -> anyhow::Result<HarnessRun> {
        let (keeper, id) = (self.keeper.clone(), self.id.clone());
        let shared = Arc::clone(&self.shared);
        let turns = self
            .forward
            .turns
            .for_run(run.run_id(), self.harness.plan());
        let mut run = run
            .in_workspace(&self.workspace)?
            .with_conversation_turns(turns)
            .with_journal(self.journal.clone())
            .hold_run_end();
        if let Some(requester) = self.step_approvals() {
            run = run.with_permission_requester(requester);
        }
        if let Some(versions) = &self.forward.versions {
            run = run
                .with_artifact_publisher(versions.clone())
                .with_artifact_resolver(versions.clone());
        }
        Ok(run.on_checkpoint(move |checkpoint| {
            // Kept after the run ends too, so that a step can be run
            // again from where the run last rested (RER-6).
            shared
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .last_checkpoint = Some(checkpoint.clone());
            keeper.rested(&id, checkpoint);
        }))
    }

    /// Who the run's step agents ask before a call whose tool asks first:
    /// the server, as a turn of the session does, the request naming this
    /// run, the question and its answer journaled on the run's thread. A
    /// call nobody answers in time is denied.
    fn step_approvals(&self) -> Option<Arc<dyn sven_tool_api::PermissionRequester>> {
        let (pending, ask) = self.forward.approvals.as_ref()?;
        let remote = crate::approvals::RemoteApprovals {
            session_id: self.forward.session_id,
            pending: pending.clone(),
            ask: ask.clone(),
            timeout: crate::approvals::APPROVAL_TIMEOUT,
            // A run is in no answer, and asks what a turn of the owner's
            // asks: who started it is the server's to judge.
            turn: crate::approvals::TurnAuthority::default(),
            run: Some(self.id.clone()),
            approved: Arc::default(),
        };
        let journaled =
            sven_frontend::journal::journaled_requester(Arc::new(remote), self.journal.clone());
        Some(Arc::new(crate::approvals::LoopStepApprovals(journaled)))
    }

    pub(super) fn harness(&self) -> &Harness {
        &self.harness
    }

    pub(super) fn revision(&self) -> &HarnessBundle {
        &self.revision
    }

    /// The runs this one continued, oldest first.
    pub(super) fn earlier_runs(&self) -> &[String] {
        &self.earlier_runs
    }

    /// Tells the run its loop changed: it ends superseded at its next safe
    /// boundary. A run that is not executing yet is told once it is.
    pub(super) fn supersede(&self) {
        if !self.steering.supersede() {
            self.shared().supersede_wanted = true;
        }
    }

    /// A person's decision on an uncertain task the run waits at.
    pub(super) fn resolve(
        &self,
        task: &str,
        decision: sven_vocab::Resolution,
        by: Option<&str>,
    ) -> bool {
        self.steering.resolve(task, decision, by)
    }

    /// A person's "Stop here": the step whose turn is in flight rests Blocked
    /// when the turn ends.
    pub(super) fn stop_step(&self) -> bool {
        self.steering.stop_step()
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    /// A step rests Blocked, waiting for a person's decision.
    pub(super) fn blocked(&self) -> bool {
        self.shared().blocked
    }

    /// Where the run last rested, also after it ended.
    pub(super) fn last_checkpoint(&self) -> Option<HarnessCheckpoint> {
        self.shared().last_checkpoint.clone()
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
    /// The item of a repeated step the running step execution runs.
    pub(super) fn item(&self) -> Option<String> {
        self.shared().item.clone()
    }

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
        let following = tokio::spawn(follow(
            events,
            Arc::clone(&self.shared),
            self.forward.clone(),
            self.journal.thread(),
            self.steering.clone(),
        ));
        let (shared, journal, forward, keeper) = (
            Arc::clone(&self.shared),
            self.journal.clone(),
            self.forward.clone(),
            self.keeper.clone(),
        );
        let mut options = RunOptions::new()
            .cancel(self.cancel.clone())
            .suspend_on(self.suspend.clone());
        if let Some(prices) = self.token_prices.clone() {
            options = options.token_prices(prices);
        }
        let suspend = self.suspend.clone();
        let settled = Arc::clone(&self.settled);
        let driving = tokio::spawn(async move {
            let outcome = run.execute(options).await;
            let checkpoint = run.checkpoint();
            let run_id = run.run_id().to_string();
            let superseded = matches!(&outcome, Ok(outcome) if outcome.superseded());
            let paused = suspend.is_cancelled() && checkpoint.is_some() && !superseded;
            // Kept before the status changes, so a restart finds what a
            // command that saw the end relies on.
            if paused {
                keeper.paused(&run_id, true, checkpoint.clone());
            } else if superseded {
                keeper.superseded(&run_id, checkpoint.clone());
            } else {
                keeper.ended(&run_id);
            }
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
            // The run's end, the trace's (held back) or the host's own,
            // names the records the server kept; it is journaled before the
            // status changes, as the trace's end always was.
            let end = run.take_run_end().or_else(|| {
                ending.map(|(conclusion, reason)| Body::RunEnded {
                    run: run_id.clone(),
                    conclusion,
                    outcome: None,
                    reason: Some(reason),
                    trajectory: None,
                    audit: None,
                })
            });
            if let Some(end) = end {
                let kept = records::keep(
                    forward.journals.as_deref(),
                    &journal,
                    forward.session_id,
                    run.records(),
                )
                .await;
                end_with_records(&journal, end, &kept).await;
            }
            {
                let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
                shared.position = None;
                shared.waiting = None;
                shared.blocked = false;
                if checkpoint.is_some() {
                    shared.last_checkpoint = checkpoint.clone();
                }
                if paused {
                    shared.status = Status::Paused;
                    shared.checkpoint = checkpoint.clone();
                } else {
                    shared.status = Status::Ended;
                    forward.activity.set_loop_active(false);
                }
            }
            settled.notify_waiters();
            let _ = forward
                .uploads
                .send(Upload::Journal(forward.session_id))
                .await;
            if superseded {
                let _ = forward.superseded.send(Superseded {
                    run: run_id,
                    checkpoint,
                });
            }
        });
        self.tasks = vec![following.abort_handle(), driving.abort_handle()];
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
        let run = self.prepared(self.harness.resume(checkpoint)?)?;
        self.keeper.paused(&self.id, false, None);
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
        self.keeper.ended(&self.id);
        self.forward.activity.set_loop_active(false);
        let (journal, run) = (self.journal.clone(), self.id.clone());
        let written = tokio::task::spawn_blocking(move || {
            journal.record(Body::RunEnded {
                run,
                conclusion: RunConclusion::Cancelled,
                outcome: None,
                reason: Some("cancelled while paused".into()),
                trajectory: None,
                audit: None,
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

    /// The version of the subject the waiting gate reviews, when it names one.
    pub(super) fn waiting_subject(&self) -> Option<String> {
        self.shared().waiting_subject.clone()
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

/// Journals `end`, naming the records the server kept, and flags each it
/// did not keep.
async fn end_with_records(journal: &Journal, mut end: Body, kept: &records::Kept) {
    kept.name_in(&mut end);
    let (journal, gaps) = (journal.clone(), kept.gaps.clone());
    let written = tokio::task::spawn_blocking(move || {
        let end = journal.record(end)?;
        for detail in gaps {
            journal.record(Body::DiagnosticFlag {
                flag: sven_journal::DiagnosticKind::Error,
                detail,
                refs: vec![end.id()],
            })?;
        }
        std::io::Result::Ok(())
    })
    .await;
    if !matches!(written, Ok(Ok(()))) {
        tracing::warn!("a loop run's end was not journaled");
    }
}

/// Follows a run's events: keeps the step execution it is at (as the
/// journal names it, through the same fold), forwards its harness events on
/// the event stream, and has its journal uploaded at each.
async fn follow(
    mut events: tokio::sync::broadcast::Receiver<SessionEvent>,
    shared: Arc<Mutex<Shared>>,
    forward: Forward,
    thread: String,
    steering: HarnessSteering,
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
                HarnessEvent::PersonAsked { gate, subject, .. } => {
                    shared.waiting = Some(gate.clone());
                    shared.waiting_subject = subject.as_ref().map(|s| s.of.clone());
                }
                HarnessEvent::PersonAnswered { .. } => {
                    shared.waiting = None;
                    shared.waiting_subject = None;
                }
                HarnessEvent::Blocked { .. } => shared.blocked = true,
                HarnessEvent::Unblocked { .. } => shared.blocked = false,
                // The run waits at the step of an interrupted task, also when
                // it resumed after a restart and started no step since.
                HarnessEvent::Uncertain { step, .. }
                    if shared.position.as_ref().is_none_or(|(at, _)| at != step) =>
                {
                    shared.position = Some((step.clone(), 0));
                }
                _ => {}
            }
        }
        // The run announces itself once it executes: the news that its loop
        // changed, which came earlier, can be told now.
        {
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            if shared.supersede_wanted && steering.supersede() {
                shared.supersede_wanted = false;
            }
        }
        for folded in fold.observe(&event, &thread) {
            let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
            match folded.body {
                Body::StepStarted {
                    step,
                    attempt,
                    item,
                    ..
                } => {
                    shared.position = Some((step, attempt.unwrap_or(1)));
                    shared.item = item;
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
                part: None,
                offset: None,
            })))
            .await;
        let _ = forward.uploads.send(Upload::Journal(session_id)).await;
    }
}
