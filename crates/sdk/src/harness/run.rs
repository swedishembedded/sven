// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! One harness execution: the kernel session a [`HarnessRun`] drives, its
//! outcome, and the trace it publishes.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use sven_harness_runtime::{
    apply_to_snapshot, HarnessMachine, HarnessRunData, HarnessRunState, RunValues, TraceRecord,
    OUTCOME_FACT,
};
use sven_harness_spec::{HarnessBundle, HarnessPlan};
use sven_hsm::submachine::ErasedMachine;
use sven_hsm::Snapshot;
use sven_vocab::{HarnessEvent, SessionEvent};
use tokio::sync::broadcast;

use super::handoff::{
    check_input_files, ItemCheckpointSink, Keepers, PublicationSink, StepCheckpointSink,
};
use super::live_trajectory;
pub use super::outcome::{HarnessFailure, HarnessOutcome};
use super::record::{start_checkpoint, Recorder};
use super::run_support::{
    checkpoint_at, conclusion_of, config_for, harness_tools, outcome_of, project_instructions,
    publish_trace, settle_cancel, WIND_DOWN,
};
use super::scratchpad::{Choices, Scratchpad};
use super::trajectory::Evidence;
use super::HarnessCheckpoint;
use crate::engine::Engine;
use crate::error::CallError;
use crate::meter::Meter;
use crate::run::{RunConclusion, RunOptions};
use crate::session::{answer_gates, project_context, SessionParts};

/// The mode a harness run builds under: it only picks the built-in tool
/// profile's default (the engine's toolset overrides it); the machine and
/// its policy come from [`sven_bootstrap::RuntimeBuilder::with_machine`].
const HARNESS_MODE: &str = "agent";

/// One execution of a harness: an independent kernel session, run to a
/// terminal outcome or a bound.
///
/// A run executes once; the way to run again is a new [`super::Harness::start`],
/// and the way to continue a stopped run is [`super::Harness::resume`]. Runs are
/// independent: many can be in flight through one engine at once.
pub struct HarnessRun {
    pub(super) engine: Engine,
    pub(super) plan: Arc<HarnessPlan>,
    /// A fresh run's inputs (unset for a resumed one: its state has them).
    pub(super) inputs: Value,
    /// The bundle a fresh run builds from, when the harness is a package
    /// with imports: the imports travel with the run and the run pins the
    /// bundle's digest.
    bundle: Option<Arc<HarnessBundle>>,
    /// The pinned bundle digest (unset for a document-only harness and a
    /// resumed run, whose state has its own).
    pub(super) bundle_digest: Option<String>,
    /// The id this run's events are published under.
    pub(super) run_id: String,
    /// The machine a resume starts from, with its policy and snapshot.
    restored: Option<RestoredMachine>,
    pub(super) events: super::run_journal::RunEvents,
    /// Where the run records its journal, when it was given one.
    pub(super) journal: Option<sven_journal::Journal>,
    trace_tx: broadcast::Sender<TraceRecord>,
    /// The checkpoint of a run stopped by a bound, after [`Self::execute`].
    checkpoint: Option<HarnessCheckpoint>,
    pub(super) executed: bool,
    /// The input log, when recording is on (see `record.rs`).
    pub(super) recorder: Option<Recorder>,
    /// What the trajectory is built from, after [`Self::execute`].
    pub(super) evidence: Option<Evidence>,
    /// The directory this run works in, when it is not the engine's.
    pub(super) workspace: Option<sven_tool_api::PathScope>,
    /// What the run's directory held when [`Self::execute`] began, before any
    /// task acted in it.
    pub(super) workspace_revision: Option<sven_workspace::WorkspaceRevision>,
    /// Told of a checkpoint whenever a `for_each` item has completed.
    pub(super) item_checkpoint: Option<ItemCheckpointSink>,
    pub(super) publication: Option<PublicationSink>,
    /// Where the published files are kept as versions, when the host has one.
    pub(super) artifact_publisher: Option<Arc<dyn super::ArtifactPublisher>>,
    /// The first publication the publisher refused.
    pub(super) publish_failure: super::artifact_store::Failure,
    pub(super) step_checkpoint: Option<StepCheckpointSink>,
    /// Told of the conversations that changed whenever an item has finished.
    pub(super) item_conversations: Option<live_trajectory::ConversationSink>,
    /// Whether the trajectory file a gate reads outlives the run.
    pub(super) keep_trajectory_file: bool,
    /// The directory the host chose for this run, if it chose one.
    pub(super) scratchpad_choice: Option<std::path::PathBuf>,
    /// What the host provided the run, known once it executes.
    pub(super) run_values: RunValues,
    /// What the run's records may be used for, when the host said.
    pub(super) usage_record: Option<super::UsageRecord>,
    pub(super) steering: super::HarnessSteering,
    /// Where the run's artifact inputs are resolved, when the host said.
    pub(super) artifacts: Option<Arc<dyn super::ArtifactResolver>>,
    /// What the run has spent on model calls, in micro-dollars (see
    /// `budgets.rs`); a resumed run starts from its checkpoint's.
    pub(super) spent: Arc<std::sync::atomic::AtomicU64>,
    /// The task with an outside effect a resumed run's checkpoint
    /// interrupted: the run starts by marking it uncertain.
    pub(super) uncertain: Option<String>,
    /// The superseded run a fresh run continues.
    pub(super) continuation: Option<sven_harness_runtime::Continuation>,
    /// Who a call of a tool that asks first asks (`requester.rs`).
    pub(super) permission_requester: Option<Arc<dyn sven_tool_api::PermissionRequester>>,
    /// Takes the turns of the run's `conversation` steps
    /// (`conversation_turns.rs`).
    pub(super) conversation_turns: Option<Arc<dyn sven_bootstrap::ConversationTurns>>,
}

struct RestoredMachine {
    machine: Box<dyn ErasedMachine>,
    policy: sven_hsm::PermissionPolicy,
    snapshot: Snapshot,
    /// How many trace records the snapshot already carried: the live
    /// stream continues after them.
    trace_len: usize,
}

impl HarnessRun {
    pub(super) fn starting(
        engine: Engine,
        plan: Arc<HarnessPlan>,
        inputs: Value,
        bundle: Option<Arc<HarnessBundle>>,
        bundle_digest: Option<String>,
    ) -> Self {
        Self::new(engine, plan, inputs, bundle, bundle_digest, None, None)
    }

    pub(super) fn resumed(
        engine: Engine,
        plan: Arc<HarnessPlan>,
        machine: Box<dyn ErasedMachine>,
        policy: sven_hsm::PermissionPolicy,
        snapshot: Snapshot,
        run_id: String,
    ) -> Self {
        let trace_len = HarnessRunState::load(&snapshot.context).trace.len();
        Self::new(
            engine,
            plan,
            Value::Null,
            None,
            None,
            Some(RestoredMachine {
                machine,
                policy,
                snapshot,
                trace_len,
            }),
            Some(run_id),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new(
        engine: Engine,
        plan: Arc<HarnessPlan>,
        inputs: Value,
        bundle: Option<Arc<HarnessBundle>>,
        bundle_digest: Option<String>,
        restored: Option<RestoredMachine>,
        run_id: Option<String>,
    ) -> Self {
        Self {
            engine,
            plan,
            inputs,
            bundle,
            bundle_digest,
            run_id: run_id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
            restored,
            events: super::run_journal::RunEvents::default(),
            journal: None,
            trace_tx: broadcast::channel(256).0,
            checkpoint: None,
            executed: false,
            recorder: None,
            evidence: None,
            workspace: None,
            workspace_revision: None,
            item_checkpoint: None,
            publication: None,
            artifact_publisher: None,
            publish_failure: super::artifact_store::Failure::default(),
            step_checkpoint: None,
            item_conversations: None,
            keep_trajectory_file: false,
            scratchpad_choice: None,
            run_values: RunValues::default(),
            usage_record: None,
            steering: super::HarnessSteering::default(),
            artifacts: None,
            spent: Arc::default(),
            uncertain: None,
            continuation: None,
            permission_requester: None,
            conversation_turns: None,
        }
    }

    /// The data a fresh run starts from: the bundle's, with its digest
    /// pinned, or the plan's alone.
    fn fresh_data(&self) -> Result<HarnessRunData, CallError> {
        let data = match &self.bundle {
            Some(bundle) => HarnessRunData::from_bundle(bundle, self.inputs.clone())
                .map_err(|e| CallError::Precondition(format!("cannot start: {e}")))?,
            None => HarnessRunData::from_parts((*self.plan).clone(), self.inputs.clone()),
        };
        Ok(data)
    }

    /// Subscribes to the session events the run's kernel publishes.
    pub fn events(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }

    /// The id this run's events are published under. A resumed run keeps
    /// the id its checkpoint carried, so its two episodes' events read as
    /// one run's.
    #[must_use]
    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Subscribes to the run's structured lifecycle trace: one record per
    /// completed step, retry, child, join and failure, in order. A resumed
    /// run's stream continues after the records its checkpoint carried.
    pub fn subscribe_trace(&self) -> broadcast::Receiver<TraceRecord> {
        self.trace_tx.subscribe()
    }

    /// The checkpoint of a run that a bound stopped, after
    /// [`Self::execute`].
    ///
    /// [`super::Harness::resume`] continues it under the same program.
    #[must_use]
    pub fn checkpoint(&self) -> Option<HarnessCheckpoint> {
        self.checkpoint.clone()
    }

    /// [`Self::execute`] without its journal (`run_journal.rs`).
    pub(super) async fn execute_unjournaled(
        &mut self,
        bounds: RunOptions,
    ) -> Result<HarnessOutcome, CallError> {
        if self.executed {
            return Err(CallError::Precondition(
                "this run already executed; start a new run or resume its checkpoint".to_string(),
            ));
        }
        self.executed = true;
        // With no conversation to take its turns, a run whose steps say
        // `context: conversation` makes one that all such steps share
        // (SL-SPEC-014 SCX-5).
        if self.plan.context.is_some() && self.conversation_turns.is_none() {
            let agent = Arc::new(tokio::sync::Mutex::new(self.engine.agent(HARNESS_MODE)));
            let plan = Arc::clone(&self.plan);
            let run_id = self.run_id.clone();
            let turns = super::conversation_turns::AgentTurns::open(agent, &plan, run_id).await;
            self.conversation_turns = Some(Arc::new(turns));
        }
        self.workspace_revision = self
            .working_directory()
            .and_then(|dir| sven_workspace::workspace_revision(&dir));
        let mut resumed = self.restored.take();

        // A project root, discovered as the CLI discovers its project,
        // confines the built-in tools; without one there is no project.
        let paths = self
            .workspace
            .clone()
            .unwrap_or_else(|| self.engine.paths());
        let root = paths.root().map(std::path::Path::to_path_buf);
        let mut runtime_ctx = project_context(&self.engine, paths);
        if let Some(bundle) = &self.bundle {
            super::package_skills::add(&runtime_ctx.skills, bundle, self.engine.skill_origins());
        }
        // The run's agent steps recall any earlier output of the run's
        // conversation by id, read only (CTX-3): the conversation is the
        // unit a run may read.
        runtime_ctx.journal = self.journal.as_ref().map(sven_journal::Journal::for_tools);
        // What the run's model requests cost is counted by the executor that
        // makes them, so a request that spends the budget is also the last.
        let budgets = Arc::new(super::budgets::Budgets::new(
            &self.run_id,
            bounds.max_output_tokens,
            self.plan.limits.as_ref().and_then(|l| l.max_cost_microusd),
            Arc::clone(&self.spent),
            bounds.token_prices.clone(),
        ));
        runtime_ctx.usage_gate = Some(Arc::clone(&budgets) as Arc<dyn sven_bootstrap::UsageGate>);
        runtime_ctx
            .conversation_turns
            .clone_from(&self.conversation_turns);

        // The run's private directory, settled before anything is built on it.
        // A fresh run's data is built here because the document's scratchpad
        // is a template over its inputs.
        let mut restored_state = resumed
            .as_ref()
            .map(|restored| HarnessRunState::load(&restored.snapshot.context));
        if resumed.is_none() {
            let resolver = self.artifacts.as_deref();
            super::artifacts::resolve_inputs(
                &self.plan,
                &mut self.inputs,
                root.as_deref(),
                resolver,
            )
            .await?;
        }
        let fresh = match resumed {
            Some(_) => None,
            None => Some(self.fresh_data()?),
        };
        if fresh.is_some() {
            check_input_files(&self.plan, &self.inputs, root.as_deref())?;
        }
        let recorded = restored_state
            .as_ref()
            .and_then(|state| state.run_values().scratchpad);
        let document = match fresh.as_ref().map(HarnessRunData::document_scratchpad) {
            Some(Err(why)) => return Err(CallError::Precondition(why)),
            Some(Ok(dir)) => dir,
            None => None,
        };
        let scratch = Scratchpad::resolve(&Choices {
            host: self.scratchpad_choice.as_deref(),
            recorded: recorded.as_deref(),
            document,
            run_id: &self.run_id,
            workspace: root.as_deref(),
        })?;
        let reads_trajectory = sven_harness_runtime::plan_reads_trajectory(&self.plan);
        self.run_values = scratch.run_values(reads_trajectory);
        // Read once, when the run starts: a resumed run keeps the text its
        // checkpoint carries.
        if fresh.is_some() && sven_harness_runtime::plan_reads_project_instructions(&self.plan) {
            self.run_values.project_instructions = Some(project_instructions(
                runtime_ctx.project_context_file.as_deref(),
            )?);
        }
        if let Some(restored) = resumed.as_mut() {
            // A resumed run continues in the directory it now has, which is
            // the recorded one unless the host chose another.
            apply_to_snapshot(&mut restored.snapshot, &self.run_values);
            restored_state = Some(HarnessRunState::load(&restored.snapshot.context));
        }

        // The children this run starts leave their records here, for the
        // trajectory to embed.
        let children = sven_bootstrap::child_records::ChildRecords::default();
        let trajectory_slot = live_trajectory::Slot::default();
        let human = self.engine.human();
        let (builder, abort_slot) = self.engine.session_builder(SessionParts {
            config: config_for(&self.plan, self.engine.config()),
            mode: HARNESS_MODE.to_string(),
            runtime: runtime_ctx,
            decoding: bounds.decoding,
            extra_tools: harness_tools(
                root.as_deref(),
                &self.engine.config().tools.path_prefix,
                self.engine.tools(),
                live_trajectory::hook(&trajectory_slot),
            ),
            human: human.clone(),
        });
        let mut builder = builder
            .with_child_records(children.clone())
            .with_audit_log_path(self.engine.audit_log_or(scratch.audit_log()))
            .with_harnesses(self.engine.harness_registry())
            .with_required_mcp_servers(&super::run_support::named_mcp_servers(
                &self.plan,
                &self.engine.config(),
            ));
        if let Some(roles) = self.engine.model_roles() {
            builder = builder.with_model_roles(roles);
        }
        if let Some(requester) = self.permission_requester.clone() {
            builder = builder.with_permission_requester(requester);
        }

        let resumed_trace_len = resumed.as_ref().map_or(0, |r| r.trace_len);
        let kickoff =
            super::run_support::kickoff(restored_state.as_ref(), self.uncertain.as_deref());
        // What the run is running and what it started with, as its first
        // event names them. A resumed run reads both off its snapshot
        // state; a fresh run knows them from its harness.
        let (run_inputs, run_bundle_digest) = match &restored_state {
            Some(state) => (state.inputs.clone(), state.bundle_digest.clone()),
            None => (self.inputs.clone(), self.bundle_digest.clone()),
        };

        // The machine and the policy it answers for. A fresh run's policy is
        // the plan's declared capabilities; a resumed run's comes with the
        // machine.
        let start = self
            .recorder
            .as_ref()
            .zip(resumed.as_ref())
            .map(|(_, restored)| {
                start_checkpoint(
                    &self.plan.digest,
                    &self.run_id,
                    &restored.snapshot,
                    self.spent(),
                )
            });
        let (mut machine, policy) = match resumed {
            Some(restored) => {
                builder = builder.with_kernel_snapshot(restored.snapshot.clone());
                (restored.machine, restored.policy)
            }
            None => {
                // A package run pins the bundle's digest, exactly as a
                // resume does: a fresh start is not a way to run a bundle
                // without its program.
                let data = fresh
                    .ok_or_else(|| {
                        CallError::Infrastructure(anyhow::anyhow!(
                            "a fresh run's data is built before its session"
                        ))
                    })?
                    .with_run_values(self.run_values.clone());
                let policy = HarnessMachine::permission_policy_for(&data);
                let mut machine = HarnessMachine::new(data);
                if let Some(continuation) = self.continuation.clone() {
                    machine = machine
                        .with_continuation(continuation)
                        .map_err(|problems| CallError::Precondition(problems.join("; ")))?;
                }
                (
                    Box::new(sven_hsm::Hsm::new(machine)) as Box<dyn ErasedMachine>,
                    policy,
                )
            }
        };
        if let Some(recorder) = self.recorder.as_mut() {
            machine = recorder.attach(machine, start);
        }
        // The host's ceiling narrows the document's declaration, a fresh
        // run's and a resumed run's alike; it never adds to it.
        let policy = match self.engine.host_policy() {
            Some(ceiling) => policy.intersect(&ceiling),
            None => policy,
        };
        builder = builder.with_machine(machine, policy);
        let keepers = Keepers {
            plan: Arc::clone(&self.plan),
            run_id: self.run_id.clone(),
            item_checkpoint: self.item_checkpoint.clone(),
            publication: self.publication.clone(),
            store: self.artifact_publisher.clone().map(|publisher| {
                Arc::new(super::artifact_store::Store {
                    publisher,
                    workspace: root.clone(),
                    run_id: self.run_id.clone(),
                    failure: self.publish_failure.clone(),
                    journal: self.journal.clone(),
                })
            }),
            step_checkpoint: self.step_checkpoint.clone(),
            spent: Arc::clone(&self.spent),
        };
        // The journal's barrier first: a checkpoint never covers an entry
        // the journal lacks (`run_journal.rs`).
        if let Some(barrier) = super::run_journal::chain(
            self.events.trace_barrier(
                resumed_trace_len,
                root.clone(),
                super::run_artifacts::ArtifactNotes::of(
                    &self.plan,
                    &run_inputs,
                    self.artifact_publisher.is_some(),
                ),
            ),
            keepers.barrier(resumed_trace_len),
        ) {
            builder = builder.with_dispatch_barrier(barrier);
        }

        let session = builder
            .build_session()
            .await
            .map_err(CallError::Infrastructure)?;
        super::run_support::require_tools(&self.plan, &session.handle.tool_registry().names())?;
        self.steering.attach(Some(session.handle.clone()));
        answer_gates(
            session.channels,
            crate::RunId::from_text(&self.run_id),
            human,
        );

        let source = (reads_trajectory || self.item_conversations.is_some()).then(|| {
            Arc::new(live_trajectory::Source {
                engine: self.engine.clone(),
                plan: Arc::clone(&self.plan),
                run_id: self.run_id.clone(),
                bundle_digest: self.bundle_digest.clone(),
                handle: session.handle.clone(),
                children: children.clone(),
                tap: session.runtime.snapshots(),
            })
        });
        let live = source.clone().filter(|_| reads_trajectory);
        let mut handoff = self
            .item_conversations
            .take()
            .zip(source)
            .map(|(sink, source)| live_trajectory::Handoff::new(sink, source));
        let _dir = live.as_ref().map(|_| {
            live_trajectory::Cleanup::of(scratch.trajectory_file(), self.keep_trajectory_file)
        });
        if let Some(live) = &live {
            let writer = Arc::clone(live);
            let _ = trajectory_slot.set(Arc::new(move |path| writer.write(path)));
        }

        // The run announces itself before its first step: which program,
        // which imports, which inputs.
        self.events
            .announce(SessionEvent::Harness {
                run_id: self.run_id.clone(),
                event: HarnessEvent::Started {
                    plan_digest: self.plan.digest.clone(),
                    bundle_digest: run_bundle_digest,
                    input_digest: HarnessPlan::canonical_digest(&run_inputs),
                },
            })
            .await;

        let spent_out = budgets.exhausted();
        if spent_out.is_none() && !session.handle.sink().emit(kickoff).await {
            return Err(CallError::Infrastructure(anyhow::anyhow!(
                "kernel event queue closed before the run was started"
            )));
        }

        let started = std::time::Instant::now();
        let mut meter = Meter::default();
        // The first hard failure the session reports. The machine's own
        // retry and failure handling answers effect failures; what reaches
        // here is what the machine could not absorb.
        let mut failure: Option<String> = None;
        // Set by the first bound that fires; the run then winds down and
        // reports it rather than the machine's own ending.
        let mut stopped: Option<RunConclusion> = None;
        if let Some(stop) = spent_out {
            self.events.send(stop.event);
            stopped = Some(stop.conclusion);
            session.runtime.cancel();
        }
        let mut publish_failed = false;
        let mut emitted_trace = resumed_trace_len;
        let mut rest = super::run_support::Rest::default();
        let cancel = bounds.cancel.clone().unwrap_or_default();
        let suspend = bounds.suspend.clone().unwrap_or_default();
        let deadline = tokio::time::sleep(bounds.deadline.unwrap_or(Duration::MAX / 4));
        tokio::pin!(deadline);
        // How long a stopped run may take to wind down before it is left.
        let mut wind_down = std::pin::pin!(tokio::time::sleep(if stopped.is_some() {
            Duration::ZERO
        } else {
            Duration::MAX / 4
        }));
        // When the previous trace record was observed: a step's duration
        // is the gap between observations.
        let mut observed: Option<tokio::time::Instant> = None;

        // The select loop borrows the runtime for its capture requests; it
        // must be over - the borrow dropped - before the run's final state
        // is joined below.
        {
            let mut observations = session.handle.subscribe_observations();
            // A capture is served when the kernel has nothing left to do; it
            // carries the trace as it stands, which is what the live stream
            // publishes from. `None` means the consumer task is gone - the
            // run is over, and the final state comes from the join below.
            let mut settled = Box::pin(session.runtime.capture());
            // The tap shows the run after every dispatch, in the middle of a
            // long model turn too, where a capture would still be waiting:
            // the trace goes out, and item checkpoints are taken, as the run
            // goes. It is dropped from the select once the runtime is gone.
            let mut tap = session.runtime.snapshots();
            let mut tap_open = true;
            // A suspension that waits for the turn of the conversation's
            // agent in flight to end instead of cutting it (PLY-6).
            let mut pausing = false;

            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled(), if stopped.is_none() => {
                        stopped = Some(RunConclusion::Cancelled);
                        settle_cancel(&session.handle, &abort_slot, wind_down.as_mut()).await;
                    }
                    () = suspend.cancelled(),
                        if stopped.is_none() && bounds.suspend.is_some() && !pausing =>
                    {
                        let turn_in_flight = tap
                            .borrow()
                            .as_ref()
                            .is_some_and(|snapshot| {
                                HarnessRunState::load(&snapshot.context).conv.is_some()
                                    && snapshot.state == "WaitingForModel"
                            });
                        if turn_in_flight && self.steering.pause() {
                            pausing = true;
                        } else {
                            stopped = Some(RunConclusion::Timeout);
                            session.runtime.cancel();
                            wind_down.as_mut().reset(tokio::time::Instant::now() + WIND_DOWN);
                        }
                    }
                    () = &mut deadline, if stopped.is_none() && bounds.deadline.is_some() => {
                        stopped = Some(RunConclusion::Timeout);
                        session.runtime.cancel();
                        wind_down.as_mut().reset(tokio::time::Instant::now() + WIND_DOWN);
                    }
                    () = self.publish_failure.failed(), if !publish_failed => {
                        publish_failed = true;
                        if stopped.is_none() {
                            if let Some(event) = self.publish_failure.event(&self.run_id) {
                                self.events.send(event);
                            }
                            stopped = Some(RunConclusion::AgentError);
                            settle_cancel(&session.handle, &abort_slot, wind_down.as_mut()).await;
                        }
                        self.publish_failure.acknowledge();
                    }
                    () = &mut wind_down, if stopped.is_some() => break,
                    event = observations.recv() => {
                        let event = match event {
                            Ok(event) => Some(event),
                            Err(broadcast::error::RecvError::Closed) => break,
                            Err(broadcast::error::RecvError::Lagged(count)) => {
                                self.events.send(SessionEvent::EventsDropped { count });
                                None
                            }
                        };
                        if let Some(event) = &event {
                            meter.observe(event, None);
                            if let SessionEvent::Error(message) = event {
                                failure.get_or_insert_with(|| message.clone());
                            }
                        }
                        // The verdict was taken when the request's usage was
                        // counted, which a lagging stream cannot lose.
                        if let Some(stop) = budgets.take_stop().filter(|_| stopped.is_none()) {
                            self.events.send(stop.event);
                            stopped = Some(stop.conclusion);
                            session.runtime.cancel();
                            wind_down.as_mut().reset(tokio::time::Instant::now() + WIND_DOWN);
                        }
                        if let Some(event) = event {
                            self.events.send(event);
                        }
                    },
                    changed = tap.changed(), if tap_open => {
                        tap_open = changed.is_ok();
                        // Something was dispatched: a run that waited for a
                        // person may have its answer; watch it come to rest.
                        if rest.dispatched() {
                            settled = Box::pin(session.runtime.capture());
                        }
                        let latest = tap.borrow_and_update().clone();
                        if pausing
                            && stopped.is_none()
                            && latest.as_ref().is_some_and(|s| {
                                matches!(s.state.as_str(), "Paused" | "Blocked")
                            })
                        {
                            // The turn ended and the run rests: suspend it.
                            stopped = Some(RunConclusion::Timeout);
                            session.runtime.cancel();
                            wind_down.as_mut().reset(tokio::time::Instant::now() + WIND_DOWN);
                        }
                        if let Some(snapshot) = latest {
                            let completed_loops = publish_trace(
                                &snapshot.context,
                                &mut emitted_trace,
                                &self.trace_tx,
                                &self.events,
                                &self.run_id,
                                &mut observed,
                            );
                            live_trajectory::hand_over_finished(handoff.as_mut(), &completed_loops);
                        }
                    },
                    captured = settled.as_mut(), if !rest.awaits_person() => match captured {
                        Some(snapshot) => {
                            let completed_loops = publish_trace(
                                &snapshot.context,
                                &mut emitted_trace,
                                &self.trace_tx,
                                &self.events,
                                &self.run_id,
                                &mut observed,
                            );
                            live_trajectory::hand_over_finished(handoff.as_mut(), &completed_loops);
                            let processed = session.runtime.status().processed;
                            if rest.stalled(&snapshot, processed) {
                                failure.get_or_insert_with(|| {
                                    format!(
                                        "the harness stopped making progress while \
                                         waiting in state {}",
                                        snapshot.state
                                    )
                                });
                                stopped.get_or_insert(RunConclusion::AgentError);
                                session.runtime.cancel();
                                wind_down.as_mut().reset(tokio::time::Instant::now() + WIND_DOWN);
                            }
                            settled = Box::pin(session.runtime.capture());
                        }
                        None => break,
                    },
                }
            }
        }

        // The report carries the machine's final state and context - the
        // outcome fact, the trace, the counts - whether the run ended on
        // its own or was stopped by a bound.
        self.steering.attach(None);
        let report = session
            .runtime
            .join()
            .await
            .map_err(|e| CallError::Infrastructure(anyhow::anyhow!(e)))?;
        let run_state = HarnessRunState::load(&report.ctx);
        self.events.journal_trace(&report.ctx).await;
        publish_trace(
            &report.ctx,
            &mut emitted_trace,
            &self.trace_tx,
            &self.events,
            &self.run_id,
            &mut observed,
        );
        let result = outcome_of(&report.state_label, report.ctx.fact(OUTCOME_FACT))
            .map(|result| super::artifacts::publish_outputs(&self.plan, result, root.as_deref()))
            .map(|result| super::run_support::check_outputs(&self.plan, result));
        let state_label = report.state_label.clone();
        // A superseded run ends without a verdict and leaves its state for
        // the run that continues it.
        if stopped.is_none() && result.is_none() && state_label != "Superseded" {
            return match failure {
                Some(message) => Err(CallError::Infrastructure(anyhow::anyhow!(message))),
                None => Err(CallError::Infrastructure(anyhow::anyhow!(
                    "the harness ended without reporting an outcome"
                ))),
            };
        }
        if result.is_none() {
            // The run was stopped before a verdict: checkpoint where it
            // rests. The program it ran under is this run's plan; the run
            // state may not have recorded the digest yet if it was stopped
            // before its first step.
            self.checkpoint = Some(checkpoint_at(
                Snapshot {
                    state: report.state_label.clone(),
                    context: report.ctx,
                },
                &self.plan.digest,
                &self.run_id,
                self.spent(),
            ));
        }
        let (usage, _) = meter.finish(started.elapsed());
        let outcome = HarnessOutcome {
            conclusion: stopped.unwrap_or_else(|| conclusion_of(&state_label)),
            result,
            usage,
            trace: run_state.trace,
            steps: run_state.counts.steps,
        };
        let bundle = run_state.bundle_digest.as_deref();
        self.evidence = Some(Evidence::capture(
            &self.engine,
            &self.plan,
            &session.handle,
            &outcome,
            (bundle, &run_state.steps),
            children.finished(),
        ));
        if live.is_some() && self.keep_trajectory_file {
            live_trajectory::write_final(&scratch.trajectory_file(), self.trajectory_with_images());
        }
        Ok(outcome)
    }
}
