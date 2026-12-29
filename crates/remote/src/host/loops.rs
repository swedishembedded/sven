// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The loop commands of a conversation (`sven_control::loops`, capability
//! `loops`): start, pause, resume, cancel, edit, steer, a person's answer at
//! the gate the run waits at, and a person's control of the running step's
//! goal.
//!
//! Each is carried out at most once per request id, and only against the
//! state it was made against: a request id the conversation's journal
//! already holds an outcome for has no second effect, and a command naming a
//! run, revision, step execution or attempt that is not the current one is
//! refused with the current state. Both outcomes are journal entries
//! (`command_accepted`, `command_refused`) naming the request id and the
//! state the command left. The journal is the record of what was handled, so
//! a restarted host still knows.
//!
//! The revision the host holds is the one the last start named, changed by
//! each edit since ([`LoopRevisions`]); a run keeps the revision it started
//! with (LOOP-5). An edit that changes what a run of an earlier revision
//! started is refused with the paths (RUN-4, RUN-5); any other edit
//! supersedes that run, and a run of the new revision continues it (RUN-3,
//! `revise.rs`). A host that restarts resumes the runs it kept (RUN-8).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, Journal};
use sven_sdk::harness_edit::revision_digest;
use sven_sdk::harness_plan::HarnessBundle;
use uuid::Uuid;

use tokio::sync::mpsc;

use self::package::Package;
use super::loop_run::keep::Keeper;
use super::loop_run::{LoopRun, Status, Superseded};
use super::SessionActor;
use crate::sessions::{KeptLoop, KeptRun};

mod package;
pub(super) mod revise;
mod stop;
mod wire;

/// A conversation's loop on this host.
pub(super) struct LoopHost {
    /// The conversation.
    id: Uuid,
    /// Where its revision is held, shared with the host's fronts.
    pub(super) revisions: Arc<LoopRevisions>,
    pub(super) run: Option<LoopRun>,
    /// What the loop keeps of itself for a restart.
    keeper: Option<Keeper>,
    /// Told by a run that ended superseded; taken by the session.
    superseded: mpsc::UnboundedSender<Superseded>,
    pub(super) superseded_rx: mpsc::UnboundedReceiver<Superseded>,
    /// What the session's own agent asks of its loop through the `loop` tool
    /// (`loop_port.rs`), answered by this actor, the loop's one writer.
    pub(super) calls: mpsc::UnboundedSender<super::loop_port::HostCall>,
    pub(super) calls_rx: mpsc::UnboundedReceiver<super::loop_port::HostCall>,
    /// What the model's requests say about the loop in a person's turn
    /// (AWR-2).
    pub(super) block: sven_turn::SharedLoopBlock,
    /// The values given to the plan's inputs before a start (FLD-3), read
    /// from the journal on first use.
    prefills: Option<BTreeMap<String, serde_json::Value>>,
    /// Steps to run again in the continuation the host starts next (RER-6).
    pub(super) pending_redo: Option<sven_harness_runtime::Redo>,
    /// Told when the keeper has written the loop's record.
    pub(super) kept_written: Arc<tokio::sync::Notify>,
    /// The request ids the journal holds an outcome for, read from it on
    /// the first loop command.
    handled: Option<HashSet<String>>,
    /// Answers the calls of the model's `loop` tool while a run drives the
    /// conversation.
    pub(super) desk: Arc<sven_harness_runtime::LoopDesk>,
    /// The turns a run asks the conversation's session to take
    /// (`loop_turns.rs`).
    pub(super) turns: mpsc::UnboundedSender<super::loop_turns::LoopTurnRequest>,
    pub(super) turns_rx: mpsc::UnboundedReceiver<super::loop_turns::LoopTurnRequest>,
    /// The person wrote while a run drives the conversation, since its last
    /// prompt.
    wrote: Arc<std::sync::atomic::AtomicBool>,
    /// How many revisions the journal holds an entry for, read from it when
    /// the first is filed.
    revision_count: Option<u64>,
    /// A person's "Stop here" is ending the loop's turn in flight: that end
    /// blocks the step and must not pause the loop (`stop.rs`).
    stopping_step: bool,
}

/// A revision of a loop as the host holds it: its bundle and digest, the
/// steps protected by who wrote them (EDT-3) and the saved loop or template
/// it was written from.
#[derive(Clone, Debug)]
pub(super) struct Revision {
    pub(super) bundle: HarnessBundle,
    pub(super) digest: String,
    pub(super) protected: BTreeSet<String>,
    pub(super) source: Option<String>,
    /// The digest of the source's revision this plan was written from or
    /// saved as: the plan differs from its source when its own digest is
    /// another (SAV-1).
    pub(super) source_digest: Option<String>,
}

impl Revision {
    /// The revision `bundle` stands for.
    pub(super) fn of(bundle: HarnessBundle) -> Self {
        Self {
            digest: revision_digest(&bundle),
            bundle,
            protected: BTreeSet::new(),
            source: None,
            source_digest: None,
        }
    }

    /// The text a harness engine loads: the document alone, or the package.
    pub(super) fn text(&self) -> anyhow::Result<String> {
        if self.bundle.imports.is_empty() && self.bundle.resources.is_empty() {
            return Ok(self.bundle.document.clone());
        }
        Ok(serde_yaml::to_string(&self.bundle)?)
    }
}

/// The revision each conversation's loop holds on this host: the one place
/// it is kept, written by the conversation's session and read by the
/// host's fronts (the plan view an editor draws). It outlives a released
/// session, so its next session edits and starts from it; a closed
/// conversation's is dropped.
#[derive(Default, Debug)]
pub(super) struct LoopRevisions(Mutex<HashMap<Uuid, Arc<Revision>>>);

impl LoopRevisions {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Arc<Revision>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The revision conversation `id`'s loop holds.
    pub(super) fn get(&self, id: Uuid) -> Option<Arc<Revision>> {
        self.map().get(&id).cloned()
    }

    pub(super) fn set(&self, id: Uuid, revision: Revision) {
        self.map().insert(id, Arc::new(revision));
    }

    fn forget(&self, id: Uuid) {
        self.map().remove(&id);
    }
}

impl LoopHost {
    pub(super) fn new(id: Uuid, revisions: Arc<LoopRevisions>) -> Self {
        let (superseded, superseded_rx) = mpsc::unbounded_channel();
        let (calls, calls_rx) = mpsc::unbounded_channel();
        let (turns, turns_rx) = mpsc::unbounded_channel();
        Self {
            desk: Arc::default(),
            turns,
            turns_rx,
            wrote: Arc::default(),
            revision_count: None,
            stopping_step: false,
            calls,
            calls_rx,
            prefills: None,
            pending_redo: None,
            block: sven_turn::SharedLoopBlock::default(),
            id,
            revisions,
            run: None,
            keeper: None,
            superseded,
            superseded_rx,
            kept_written: Arc::default(),
            handled: None,
        }
    }

    /// The person wrote to the conversation: if a run drives it, its next
    /// prompt says so.
    pub(super) fn person_wrote(&self) {
        if self.active() {
            self.wrote.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Where a run of this conversation gets its turns.
    pub(super) fn turn_source(&self) -> super::loop_turns::TurnSource {
        super::loop_turns::TurnSource {
            requests: self.turns.clone(),
            wrote: Arc::clone(&self.wrote),
            desk: Arc::clone(&self.desk),
        }
    }

    pub(super) fn revision(&self) -> Option<Arc<Revision>> {
        self.revisions.get(self.id)
    }

    /// Whether a person's "Stop here" was ending the turn that just ended,
    /// and forgets it.
    pub(super) fn take_step_stop(&mut self) -> bool {
        std::mem::take(&mut self.stopping_step)
    }

    /// Pauses the run, when one is running (a person's stop of its turn).
    pub(super) fn pause_run(&self) {
        if let Some(run) = &self.run {
            run.pause();
        }
    }

    /// Whether a loop drives the conversation (DRV-2): its run has not
    /// ended, whether it runs, is paused or rests Blocked.
    pub(super) fn drives(&self) -> bool {
        self.active()
    }

    /// The id of the conversation's last run, ended or not.
    pub(super) fn last_run_id(&self) -> Option<String> {
        self.run.as_ref().map(|run| run.id().to_string())
    }

    /// Where the conversation's run is, if it has one.
    pub(super) fn run_status(&self) -> Option<Status> {
        self.run.as_ref().map(LoopRun::status)
    }

    /// The values given to the plan's inputs before a start.
    pub(super) fn set_prefills(&mut self, values: BTreeMap<String, serde_json::Value>) {
        self.prefills = Some(values);
    }

    /// Whether its run has not ended.
    pub(super) fn active(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|run| run.status() != Status::Ended)
    }

    /// Its conversation is closed: a run that has not ended is cancelled,
    /// and the revision is no longer held.
    pub(super) async fn end(&mut self) {
        self.revisions.forget(self.id);
        self.desk.close();
        if let Some(run) = self.run.take() {
            if run.status() != Status::Ended {
                run.cancel().await;
            }
        }
    }

    /// The state a command is checked against and an outcome names.
    pub(super) fn state(&self) -> LoopState {
        let run = self
            .run
            .as_ref()
            .filter(|run| run.status() != Status::Ended);
        let position = run.and_then(LoopRun::position);
        LoopState {
            run: run.map(|run| run.id().to_string()),
            revision_digest: self.revision().map(|r| r.digest.clone()),
            step: position.as_ref().map(|(step, _)| step.clone()),
            // 0: the run waits at the step without knowing the attempt again
            // (an interrupted task after a restart).
            attempt: position.map(|(_, attempt)| attempt).filter(|a| *a > 0),
            item: run.and_then(LoopRun::item),
        }
    }

    /// Whether the command was made against the current state: every field
    /// the action needs is named, and every field named is current.
    fn check(&self, command: &LoopCommand) -> Result<(), String> {
        let against = &command.against;
        for field in command.action.needs() {
            let named = match *field {
                "run" => against.run.is_some(),
                "revision_digest" => against.revision_digest.is_some(),
                "step" => against.step.is_some(),
                _ => against.attempt.is_some(),
            };
            if !named {
                return Err(format!(
                    "the command does not name the {field} it was made against"
                ));
            }
        }
        let mut current = self.state();
        // A step is run again against the run, or against the last one when
        // it ended (RER-6).
        if matches!(command.action, LoopAction::Rerun { .. }) {
            current.run = self.run.as_ref().map(|run| run.id().to_string());
        }
        let stale = |named: bool, same: bool| named && !same;
        if stale(against.run.is_some(), against.run == current.run)
            || stale(
                against.revision_digest.is_some(),
                against.revision_digest == current.revision_digest,
            )
            || stale(against.step.is_some(), against.step == current.step)
            || stale(
                against.attempt.is_some(),
                against.attempt == current.attempt,
            )
            || stale(against.item.is_some(), against.item == current.item)
        {
            return Err("made against a state that is no longer the current one".into());
        }
        Ok(())
    }
}

/// The request ids `journal` holds an outcome for.
fn handled_in(journal: &Journal) -> HashSet<String> {
    journal
        .entries()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| match entry.body {
            Body::CommandAccepted { request_id, .. } | Body::CommandRefused { request_id, .. } => {
                Some(request_id)
            }
            _ => None,
        })
        .collect()
}

impl SessionActor {
    /// Carries out one loop command, once, and records its outcome.
    pub(super) async fn loop_command(&mut self, command: LoopCommand) {
        self.run_command(command).await;
    }

    /// [`Self::loop_command`], answering how it went: `None` when it was not
    /// taken (no journal) or was handled before.
    pub(super) async fn run_command(&mut self, command: LoopCommand) -> Option<Result<(), String>> {
        let Some(journal) = self.journal().await else {
            tracing::warn!(
                "session {}: a loop command without a journal is not taken",
                self.id
            );
            return None;
        };
        if self.loops.handled.is_none() {
            let reading = journal.clone();
            let handled = tokio::task::spawn_blocking(move || handled_in(&reading))
                .await
                .unwrap_or_default();
            self.loops.handled = Some(handled);
        }
        let request_id = command.request_id.clone();
        if self
            .loops
            .handled
            .as_ref()
            .is_some_and(|h| h.contains(&request_id))
        {
            tracing::debug!(
                "session {}: loop request {request_id} was handled already",
                self.id
            );
            return None;
        }
        // A command that follows a run's end it read finds the run ended.
        if let Some(run) = &self.loops.run {
            run.settle().await;
        }
        let outcome = match self.loops.check(&command) {
            Ok(()) => match command.action.clone() {
                // These two answer with data; the rest only take effect.
                LoopAction::Save {
                    name,
                    as_new,
                    template,
                    keep_literals,
                } => {
                    let request = sven_bootstrap::loop_tool::SaveRequest {
                        name,
                        as_new,
                        template,
                        keep_literals,
                    };
                    self.save_plan(&request)
                        .await
                        .map(|saved| Some(serde_json::json!({ "saved": saved })))
                }
                LoopAction::KeepStale { step } => self.keep_stale(&step).map(Some),
                LoopAction::Library { query } => self
                    .list_library(query.as_deref().unwrap_or_default())
                    .await
                    .map(|loops| Some(serde_json::json!({ "loops": loops }))),
                action => self.carry_out(action, &journal).await.map(|()| None),
            },
            Err(stale) => Err(stale),
        };
        let state = Some(self.loops.state());
        let name = command.action.command().to_string();
        crate::console::say!(
            "[{}] {name}: {}",
            self.short(),
            if outcome.is_ok() {
                "accepted"
            } else {
                "refused"
            }
        );
        let answer = outcome.clone().map(|_| ());
        let body = match outcome {
            Ok(result) => Body::CommandAccepted {
                request_id: request_id.clone(),
                command: name,
                state,
                result,
            },
            Err(reason) => Body::CommandRefused {
                request_id: request_id.clone(),
                command: name,
                reason,
                state,
            },
        };
        let written = tokio::task::spawn_blocking(move || journal.record(body)).await;
        if !matches!(written, Ok(Ok(_))) {
            tracing::warn!(
                "session {}: a loop command's outcome was not journaled",
                self.id
            );
        }
        if let Some(handled) = self.loops.handled.as_mut() {
            handled.insert(request_id);
        }
        self.journal_due().await;
        Some(answer)
    }

    async fn carry_out(&mut self, action: LoopAction, journal: &Journal) -> Result<(), String> {
        let active = self.loops.run.as_ref().map(LoopRun::status);
        match action {
            LoopAction::Start {
                revision,
                digest,
                inputs,
                thread,
            } => {
                if matches!(active, Some(Status::Running | Status::Paused)) {
                    return Err("a run of this loop has not ended; cancel it first".into());
                }
                // A thread has one driver (DRV-2).
                if self
                    .current_goal()
                    .is_some_and(|goal| goal.status.is_active())
                {
                    return Err("a goal drives this conversation; pause or clear it first".into());
                }
                let revision = if revision.is_empty() {
                    // A start with no revision starts the plan that is held
                    // (PRO-2); it names the digest it was made against.
                    self.loops
                        .revision()
                        .map(|held| (*held).clone())
                        .ok_or("this conversation holds no plan to start")?
                } else {
                    compiled(&revision, digest.as_deref())?
                };
                // The plan as held keeps who wrote it and where it came from.
                let revision = match self.loops.revision() {
                    Some(held) if held.digest == revision.digest => (*held).clone(),
                    _ => Revision {
                        // A plan a person starts from text is the person's.
                        protected: sven_harness_spec::plan_author::protected_after(
                            "",
                            &BTreeSet::new(),
                            sven_harness_spec::plan_author::RevisionFact {
                                document: &revision.bundle.document,
                                by_person: true,
                                from_source: false,
                            },
                        ),
                        ..revision
                    },
                };
                let inputs = self.start_inputs(inputs).await;
                let harness = self.harness_of(&revision).map_err(|e| format!("{e:#}"))?;
                let journal = journal.on_thread(thread.clone());
                let keeper = Keeper::new(
                    self.context.sessions.clone(),
                    self.id,
                    KeptLoop {
                        model: self.model.clone(),
                        thread,
                        revision: revision.bundle.clone(),
                        run: None,
                    },
                    Arc::clone(&self.loops.kept_written),
                );
                let inputs = self
                    .run_inputs(&revision, &harness, inputs)
                    .map_err(|e| format!("{e:#}"))?;
                let run = harness
                    .start(inputs.clone())
                    .map_err(|e| format!("{e:#}"))?;
                let kept = KeptRun {
                    id: run.run_id().to_string(),
                    revision: revision.bundle.clone(),
                    inputs,
                    earlier_runs: Vec::new(),
                    checkpoint: None,
                    paused: false,
                    superseded: false,
                };
                let context = self
                    .run_context(journal.clone(), &keeper)
                    .map_err(|e| format!("{e:#}"))?;
                // The plan is in the journal before the run that follows it.
                let previous = self.loops.revision().map(|held| held.digest.clone());
                let accepted = revision.clone();
                self.record_revision(
                    &journal,
                    &accepted,
                    previous,
                    Vec::new(),
                    sven_vocab::loop_plan::ChangedBy::Person,
                )
                .await;
                let run = LoopRun::launch(harness, revision.bundle.clone(), run, kept, context)
                    .map_err(|e| format!("{e:#}"))?;
                self.loops.run = Some(run);
                self.loops.revisions.set(self.id, revision);
                self.loops.keeper = Some(keeper);
                Ok(())
            }
            LoopAction::Open {
                revision,
                digest,
                source,
            } => {
                if self.loops.active() {
                    return Err("a run of this loop has not ended; cancel it first".into());
                }
                let opened = compiled(&revision, digest.as_deref())?;
                let change = revise::Adopted {
                    by: sven_vocab::loop_plan::ChangedBy::Person,
                    from_source: source.is_some(),
                    source,
                    operations: vec!["open".to_string()],
                };
                self.adopt(opened.bundle, change, active, journal).await
            }
            LoopAction::Close => {
                if self.loops.active() {
                    return Err("a run of this loop has not ended; cancel it first".into());
                }
                if self.loops.revision().is_none() {
                    return Err("this conversation holds no loop".into());
                }
                self.loops.revisions.forget(self.id);
                self.loops.run = None;
                self.loops.keeper = None;
                self.loops.desk.close();
                self.loops.block.set(None);
                Ok(())
            }
            LoopAction::Fill {
                field,
                value,
                source,
            } => self.fill_field(field, value, source, journal).await,
            LoopAction::Rerun {
                step,
                item,
                with_stale,
                confirm,
            } => self.rerun(&step, item, with_stale, confirm).await,
            LoopAction::Pause => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running)) => {
                    run.pause();
                    Ok(())
                }
                _ => Err("no run of this loop is running".into()),
            },
            LoopAction::Resume => {
                let held = self.loops.revision().map(|r| r.digest.clone());
                match (&mut self.loops.run, active) {
                    (Some(run), Some(Status::Paused)) => {
                        run.resume().map_err(|e| format!("{e:#}"))?;
                        // The loop changed while the run was paused: it
                        // stops at its next boundary and is continued.
                        if held.is_some_and(|held| held != revision_digest(run.revision())) {
                            run.supersede();
                        }
                        Ok(())
                    }
                    _ => Err("no run of this loop is paused".into()),
                }
            }
            LoopAction::Cancel => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running | Status::Paused)) => {
                    run.cancel().await;
                    Ok(())
                }
                _ => Err("no run of this loop has to end".into()),
            },
            LoopAction::Edit { ops } => self.edit(ops, active, journal).await,
            LoopAction::StopStep { step } => self.stop_step(&step, active).await,
            LoopAction::Resolve { task, decision, by } => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running))
                    if run.harness().plan().task_digests.contains_key(&task) =>
                {
                    if run.resolve(&task, decision, by.as_deref()) {
                        Ok(())
                    } else {
                        Err("the run is not taking decisions now".into())
                    }
                }
                (Some(_), Some(Status::Running)) => Err(format!("the loop has no task `{task}`")),
                _ => Err("no run of this loop is running".into()),
            },
            LoopAction::Steer { text } => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running)) if run.steer(&text) => Ok(()),
                _ => Err("the step execution is not taking messages now".into()),
            },
            LoopAction::AnswerGate {
                gate,
                verdict,
                findings,
                by,
                comments,
                subject,
            } => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running))
                    if run.waiting_gate().as_deref() == Some(gate.as_str())
                        && subject.is_some()
                        && subject != run.waiting_subject() =>
                {
                    Err(format!(
                        "gate `{gate}` now reviews {}; the answer was for an earlier version",
                        run.waiting_subject().unwrap_or_default()
                    ))
                }
                (Some(run), Some(Status::Running))
                    if run.waiting_gate().as_deref() == Some(gate.as_str()) =>
                {
                    let answer = sven_vocab::PersonAnswer {
                        verdict,
                        findings,
                        by,
                        comments,
                        subject,
                    };
                    if run.answer(&gate, &answer) {
                        Ok(())
                    } else {
                        Err("the run is not taking answers now".into())
                    }
                }
                _ => Err(format!("the run does not wait at gate `{gate}`")),
            },
            LoopAction::Goal {
                control,
                objective,
                by,
            } => {
                let control = control.to_control(objective.as_deref())?;
                // The step `against` names, checked to be the running one.
                let step = self
                    .loops
                    .state()
                    .step
                    .ok_or("no step execution is running")?;
                match (&self.loops.run, active) {
                    (Some(run), Some(Status::Running))
                        if run.goal(&step, &control, by.as_deref()) =>
                    {
                        Ok(())
                    }
                    _ => Err("the step execution is not taking goal controls now".into()),
                }
            }
            // These answer with data and are carried out by `run_command`
            // before it reaches here.
            LoopAction::Save { .. } | LoopAction::KeepStale { .. } | LoopAction::Library { .. } => {
                Err("this loop action answers with data and is carried out elsewhere".into())
            }
            LoopAction::Unknown => Err("this host does not know that loop action".into()),
        }
    }

    /// A harness engine for this conversation's loop runs: the session's
    /// model through the server (none until one is chosen: a plan that takes
    /// no model turn needs none), the host's configuration with what its
    /// environment lends, the coding tools, rooted in the conversation's
    /// directory.
    fn engine(&self, package: Option<&Package>) -> anyhow::Result<sven_sdk::Engine> {
        let mut config = (*self.context.environment.merged(&self.context.config)).clone();
        // The package's scripts are found by the commands the run's tools
        // start; this process's `PATH` is not changed.
        config.tools.path_prefix = package.and_then(Package::bin).into_iter().collect();
        // The package's toolkits, confined, beside the environment's; the
        // run does not start without them.
        if let Some(package) = package {
            let mut servers = config.mcp_servers.clone();
            for (name, server) in package.servers()? {
                if servers.insert(name.clone(), server).is_some() {
                    anyhow::bail!("the package's MCP server `{name}` is named twice");
                }
            }
            config.use_package_servers(servers);
        }
        Ok(sven_sdk::Engine::builder()
            .config(Arc::new(config))
            .model_provider(self.run_model_provider()?)
            .toolset(sven_sdk::Toolset::coding())
            .project_root(self.conversation_dir()?)
            .build()?)
    }
}

/// The revision `text` stands for, refused unless it compiles and, when the
/// sender computed one, its digest is `digest`.
fn compiled(text: &str, digest: Option<&str>) -> Result<Revision, String> {
    let bundle = sven_sdk::parse_revision(text).map_err(|e| e.to_string())?;
    if let Err(e) = bundle.compile() {
        return Err(format!("the revision does not compile: {e}"));
    }
    let computed = revision_digest(&bundle);
    if let Some(digest) = digest.filter(|digest| *digest != computed) {
        return Err(format!("the revision's digest is {computed}, not {digest}"));
    }
    Ok(Revision {
        bundle,
        digest: computed,
        protected: BTreeSet::new(),
        source: None,
        source_digest: None,
    })
}
