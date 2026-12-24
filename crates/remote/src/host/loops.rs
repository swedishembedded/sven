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
//! with (LOOP-5).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_journal::{Body, Journal};
use sven_sdk::harness_edit::{apply_edits, revision_digest, EditOp, EditRefusal};
use sven_sdk::harness_plan::HarnessBundle;
use uuid::Uuid;

use super::loop_run::{Forward, LoopRun, Status};
use super::SessionActor;

/// A conversation's loop on this host.
pub(super) struct LoopHost {
    /// The conversation.
    id: Uuid,
    /// Where its revision is held, shared with the host's fronts.
    revisions: Arc<LoopRevisions>,
    run: Option<LoopRun>,
    /// The request ids the journal holds an outcome for, read from it on
    /// the first loop command.
    handled: Option<HashSet<String>>,
}

/// A revision of a loop as the host holds it: its bundle and digest.
pub(super) struct Revision {
    pub(super) bundle: HarnessBundle,
    pub(super) digest: String,
}

impl Revision {
    /// The text a harness engine loads: the document alone, or the package.
    fn text(&self) -> anyhow::Result<String> {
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
#[derive(Default)]
pub(super) struct LoopRevisions(Mutex<HashMap<Uuid, Arc<Revision>>>);

impl LoopRevisions {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Arc<Revision>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The revision conversation `id`'s loop holds.
    pub(super) fn get(&self, id: Uuid) -> Option<Arc<Revision>> {
        self.map().get(&id).cloned()
    }

    fn set(&self, id: Uuid, revision: Revision) {
        self.map().insert(id, Arc::new(revision));
    }

    fn forget(&self, id: Uuid) {
        self.map().remove(&id);
    }
}

impl LoopHost {
    pub(super) fn new(id: Uuid, revisions: Arc<LoopRevisions>) -> Self {
        Self {
            id,
            revisions,
            run: None,
            handled: None,
        }
    }

    fn revision(&self) -> Option<Arc<Revision>> {
        self.revisions.get(self.id)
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
            attempt: position.map(|(_, attempt)| attempt),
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
        let current = self.state();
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
        let Some(journal) = self.journal().await else {
            tracing::warn!(
                "session {}: a loop command without a journal is not taken",
                self.id
            );
            return;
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
            return;
        }
        // A command that follows a run's end it read finds the run ended.
        if let Some(run) = &self.loops.run {
            run.settle().await;
        }
        let outcome = match self.loops.check(&command) {
            Ok(()) => self.carry_out(command.action.clone(), &journal).await,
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
        let body = match outcome {
            Ok(()) => Body::CommandAccepted {
                request_id: request_id.clone(),
                command: name,
                state,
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
                let revision = compiled(&revision, &digest)?;
                let harness = self
                    .engine()
                    .and_then(|engine| Ok(engine.load_harness_from_str(&revision.text()?)?));
                let harness = harness.map_err(|e| format!("{e:#}"))?;
                let workspace = self.conversation_dir().map_err(|e| format!("{e:#}"))?;
                let forward = Forward {
                    session_id: self.id,
                    uploads: self.context.uploads.clone(),
                    activity: std::sync::Arc::clone(&self.activity),
                    versions: std::sync::Arc::new(super::versions::ServerVersions::new(
                        self.context.client.clone(),
                        self.id,
                        workspace.clone(),
                    )),
                };
                let run = LoopRun::start(
                    harness,
                    inputs,
                    &workspace,
                    journal.on_thread(thread),
                    forward,
                )
                .map_err(|e| format!("{e:#}"))?;
                self.loops.run = Some(run);
                self.loops.revisions.set(self.id, revision);
                Ok(())
            }
            LoopAction::Pause => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running)) => {
                    run.pause();
                    Ok(())
                }
                _ => Err("no run of this loop is running".into()),
            },
            LoopAction::Resume => match (&mut self.loops.run, active) {
                (Some(run), Some(Status::Paused)) => run.resume().map_err(|e| format!("{e:#}")),
                _ => Err("no run of this loop is paused".into()),
            },
            LoopAction::Cancel => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running | Status::Paused)) => {
                    run.cancel().await;
                    Ok(())
                }
                _ => Err("no run of this loop has to end".into()),
            },
            LoopAction::Edit { ops } => {
                let Some(held) = self.loops.revision() else {
                    return Err("this host holds no revision of the loop to edit".into());
                };
                let ops: Vec<EditOp> = ops
                    .into_iter()
                    .map(serde_json::from_value)
                    .collect::<Result<_, _>>()
                    .map_err(|e| format!("an edit operation is not one this host knows: {e}"))?;
                let edited =
                    apply_edits(&held.bundle, &ops, None).map_err(|refusal| match refusal {
                        EditRefusal::Invalid { errors } => errors
                            .iter()
                            .map(|e| format!("{}: {}", e.path, e.message))
                            .collect::<Vec<_>>()
                            .join("; "),
                        EditRefusal::Stale { current } => format!("the revision is now {current}"),
                    })?;
                let bundle = HarnessBundle {
                    document: edited.document,
                    ..held.bundle.clone()
                };
                self.loops.revisions.set(
                    self.id,
                    Revision {
                        bundle,
                        digest: edited.revision_digest,
                    },
                );
                Ok(())
            }
            LoopAction::Steer { text } => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running)) if run.steer(&text) => Ok(()),
                _ => Err("the step execution is not taking messages now".into()),
            },
            LoopAction::AnswerGate {
                gate,
                verdict,
                findings,
                by,
            } => match (&self.loops.run, active) {
                (Some(run), Some(Status::Running))
                    if run.waiting_gate().as_deref() == Some(gate.as_str()) =>
                {
                    let answer = sven_vocab::PersonAnswer {
                        verdict,
                        findings,
                        by,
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
            LoopAction::Unknown => Err("this host does not know that loop action".into()),
        }
    }

    /// A harness engine for this conversation's loop runs: the session's
    /// model through the server, the host's configuration with what its
    /// environment lends, the coding tools, rooted in the conversation's
    /// directory.
    fn engine(&self) -> anyhow::Result<sven_sdk::Engine> {
        let model = self.model_config()?;
        let provider = sven_bootstrap::model_provider::unprobed(&model)?;
        let config = self.context.environment.merged(&self.context.config);
        Ok(sven_sdk::Engine::builder()
            .config(config)
            .model_provider(provider)
            .toolset(sven_sdk::Toolset::coding())
            .project_root(self.conversation_dir()?)
            .build()?)
    }
}

/// The revision `text` stands for, refused unless it compiles and its digest
/// is `digest`.
fn compiled(text: &str, digest: &str) -> Result<Revision, String> {
    let bundle = sven_sdk::parse_revision(text).map_err(|e| e.to_string())?;
    if let Err(e) = bundle.compile() {
        return Err(format!("the revision does not compile: {e}"));
    }
    let computed = revision_digest(&bundle);
    if computed != digest {
        return Err(format!("the revision's digest is {computed}, not {digest}"));
    }
    Ok(Revision {
        bundle,
        digest: computed,
    })
}
