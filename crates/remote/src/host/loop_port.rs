// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that start reviewed workflows a
// person can watch and steer, for its clients. If your team needs expertise
// in agent workflows then you can procure our services by sending an email
// to info@swedishembedded.com.

//! The `loop` tool's port on a connected host (SL-SPEC-014 PRO-6): the
//! model's calls reach the session's own loop host directly, not over the
//! wire. Each call is a request to the session actor, which is the one
//! writer of the loop's facts, so the model's calls and a person's commands
//! meet there. A change the model makes is journaled as a revision with who
//! made it; a start, pause or resume is a loop command of the session's own,
//! carried out and recorded as a person's are.

use std::sync::Arc;

use async_trait::async_trait;
use sven_bootstrap::loop_tool::{Change, ChangeKind, Control, ConversationLoop, Held, PreFill};
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_interaction::{loop_pane, Capabilities, LoopPane, Model, Source};
use sven_journal::{Body, Content};
use sven_vocab::loop_plan::ChangedBy;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::loops::revise::Adopted;
use super::loops::{LoopRevisions, Revision};
use super::SessionActor;

/// What the tool asks of the session actor, with where the answer goes.
pub(super) enum HostCall {
    Held(oneshot::Sender<Option<Held>>),
    Pane(oneshot::Sender<Option<LoopPane>>),
    Fills(oneshot::Sender<std::collections::BTreeMap<String, serde_json::Value>>),
    Yaml(oneshot::Sender<Result<String, String>>),
    Accept(Change, oneshot::Sender<Result<String, String>>),
    Fill(PreFill, oneshot::Sender<Result<(), String>>),
    Control(Control, oneshot::Sender<Result<String, String>>),
    Saved(String, oneshot::Sender<Result<(), String>>),
}

/// Hands the session's own loop host the calls its agent makes.
#[derive(Clone)]
pub(super) struct ConversationLoops {
    pub(super) session_id: Uuid,
    pub(super) calls: mpsc::UnboundedSender<HostCall>,
    /// Answers the model's `report` and `fill` calls while a run drives the
    /// conversation.
    pub(super) desk: Arc<sven_harness_runtime::LoopDesk>,
    /// Where the plan is held, read without asking the actor.
    pub(super) revisions: Arc<LoopRevisions>,
    /// Whether the loop's run has not ended.
    pub(super) activity: Arc<super::router::Activity>,
}

impl std::fmt::Debug for ConversationLoops {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConversationLoops")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

const ENDED: &str = "the conversation has ended";

impl ConversationLoops {
    async fn ask<T>(&self, call: impl FnOnce(oneshot::Sender<T>) -> HostCall) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.calls
            .send(call(reply))
            .map_err(|_| ENDED.to_string())?;
        answer.await.map_err(|_| ENDED.to_string())
    }
}

fn held_of(revision: &Revision) -> Held {
    Held {
        bundle: revision.bundle.clone(),
        digest: revision.digest.clone(),
        protected: revision.protected.clone(),
        started: std::collections::BTreeSet::new(),
        run_active: false,
        source: revision.source.clone(),
    }
}

#[async_trait]
impl ConversationLoop for ConversationLoops {
    fn drives(&self) -> bool {
        self.activity.loop_active()
    }

    fn peek(&self) -> Option<Held> {
        self.revisions.get(self.session_id).map(|r| held_of(&r))
    }

    async fn held(&self) -> Option<Held> {
        self.ask(HostCall::Held).await.ok().flatten()
    }

    async fn pane(&self) -> Option<LoopPane> {
        self.ask(HostCall::Pane).await.ok().flatten()
    }

    async fn fills(&self) -> std::collections::BTreeMap<String, serde_json::Value> {
        self.ask(HostCall::Fills).await.unwrap_or_default()
    }

    async fn yaml(&self) -> Result<String, String> {
        self.ask(HostCall::Yaml).await?
    }

    async fn accept(&self, change: Change) -> Result<String, String> {
        self.ask(|reply| HostCall::Accept(change, reply)).await?
    }

    async fn fill(&self, fill: PreFill) -> Result<(), String> {
        self.ask(|reply| HostCall::Fill(fill, reply)).await?
    }

    async fn control(&self, control: Control) -> Result<String, String> {
        self.ask(|reply| HostCall::Control(control, reply)).await?
    }

    async fn saved(&self, name: &str) -> Result<(), String> {
        self.ask(|reply| HostCall::Saved(name.to_string(), reply))
            .await?
    }

    fn desk(&self) -> Option<Arc<sven_harness_runtime::LoopDesk>> {
        Some(Arc::clone(&self.desk))
    }
}

impl SessionActor {
    /// The model's call to its loop: answered here, where the loop's facts
    /// have one writer.
    pub(super) async fn loop_call(&mut self, call: HostCall) {
        match call {
            HostCall::Held(reply) => {
                let _ = reply.send(self.held_plan().await);
            }
            HostCall::Pane(reply) => {
                let _ = reply.send(self.pane().await);
            }
            HostCall::Fills(reply) => {
                let _ = reply.send(
                    self.snapshot_of(sven_interaction::fill_values)
                        .await
                        .unwrap_or_default(),
                );
            }
            HostCall::Yaml(reply) => {
                let _ = reply.send(
                    self.snapshot_of(sven_interaction::loop_yaml)
                        .await
                        .unwrap_or_else(|| Err("the conversation has no journal".into())),
                );
            }
            HostCall::Accept(change, reply) => {
                let _ = reply.send(self.accept_change(change).await);
                self.refresh_loop_block().await;
            }
            HostCall::Fill(fill, reply) => {
                let _ = reply.send(self.prefill(fill).await);
            }
            HostCall::Control(control, reply) => {
                let _ = reply.send(self.control_loop(control).await);
            }
            HostCall::Saved(name, reply) => {
                let _ = reply.send(
                    self.mark_saved(&name, ChangedBy::ModelInPersonTurn).await,
                );
            }
        }
    }

    /// What the next requests of a person's turn say about the loop (AWR-2):
    /// the block of the pane while the conversation has a loop, and nothing
    /// in a turn that a loop prompt started (its header says it) or in a
    /// conversation with no loop (AWR-3).
    pub(super) async fn refresh_loop_block(&mut self) {
        let block = if self.loop_turn.is_some() || self.loops.revision().is_none() {
            None
        } else {
            self.pane()
                .await
                .map(|pane| sven_interaction::loop_block(&pane))
        };
        self.loops.block.set(block);
    }

    pub(super) async fn held_plan(&mut self) -> Option<Held> {
        let revision = self.loops.revision()?;
        let mut held = held_of(&revision);
        held.run_active = self.loops.active();
        if let (true, Some(journal), Some(run)) =
            (held.run_active, self.journal().await, &self.loops.run)
        {
            let plan = run.harness().plan().clone();
            let id = run.id().to_string();
            let started = tokio::task::spawn_blocking(move || {
                let entries = journal.entries().unwrap_or_default();
                let carried = super::loops::revise::edit::carried_into(&entries, &id);
                super::loops::revise::edit::started_tasks(&plan, &entries, &id, &carried)
                    .into_keys()
                    .collect()
            })
            .await
            .unwrap_or_default();
            held.started = started;
        }
        Some(held)
    }

    /// `read` of the conversation's record as the interaction model folds it.
    pub(super) async fn snapshot_of<T: Send + 'static>(
        &mut self,
        read: impl FnOnce(&sven_interaction::Snapshot) -> T + Send + 'static,
    ) -> Option<T> {
        let journal = self.journal().await?;
        tokio::task::spawn_blocking(move || {
            let mut model = Model::main(Source::Record);
            model.apply_entries(&journal.entries().unwrap_or_default());
            read(model.snapshot())
        })
        .await
        .ok()
    }

    async fn pane(&mut self) -> Option<LoopPane> {
        self.snapshot_of(|s| loop_pane(s, Capabilities::all()))
            .await
            .flatten()
    }

    async fn accept_change(&mut self, change: Change) -> Result<String, String> {
        let journal = self
            .journal()
            .await
            .ok_or("the conversation has no journal")?;
        let held = self.loops.revision();
        if let (Some(base), Some(held)) = (&change.base, &held) {
            if *base != held.digest {
                return Err(format!(
                    "the plan changed since you read it (now {}); read it and try again",
                    held.digest
                ));
            }
        }
        let active = self.loops.run_status();
        let from_source = match change.kind {
            ChangeKind::Write { replace } => {
                if self.loops.active() {
                    return Err("a run of the plan has not ended".into());
                }
                if held.is_some() && !replace {
                    return Err("the conversation has a plan already; replace it or edit it".into());
                }
                change.source.is_some()
            }
            ChangeKind::Edit => {
                if held.is_none() {
                    return Err("the conversation holds no plan to edit".into());
                }
                false
            }
        };
        let adopted = Adopted {
            by: change.by,
            from_source,
            source: change.source,
            operations: change.operations,
        };
        self.adopt(change.bundle, adopted, active, &journal).await?;
        Ok("accepted".into())
    }

    async fn prefill(&mut self, fill: PreFill) -> Result<(), String> {
        let journal = self
            .journal()
            .await
            .ok_or("the conversation has no journal")?;
        if self.loops.revision().is_none() {
            return Err("the conversation holds no plan to fill".into());
        }
        let mut cache = self.prefilled().await;
        cache.insert(fill.name.clone(), fill.value.clone());
        self.loops.set_prefills(cache);
        let body = Body::LoopFilled {
            field: fill.name,
            value: Content::text(fill.value.to_string()),
            source: fill.source,
            found_at: fill.found_at,
            run: None,
            step: None,
        };
        let written = tokio::task::spawn_blocking(move || journal.record(body)).await;
        if matches!(written, Ok(Ok(_))) {
            Ok(())
        } else {
            Err("the value was not journaled".into())
        }
    }

    async fn control_loop(&mut self, control: Control) -> Result<String, String> {
        let current = self.loops.state();
        let (against, action, done) = match control {
            Control::Start => (
                LoopState {
                    revision_digest: current.revision_digest.clone(),
                    ..LoopState::default()
                },
                LoopAction::Start {
                    revision: String::new(),
                    digest: None,
                    inputs: serde_json::json!({}),
                    thread: "main".into(),
                },
                "Started: its steps run in this conversation, and the person sees and can steer them.",
            ),
            Control::Pause => (current, LoopAction::Pause, "Paused after the turn in flight."),
            Control::Resume => (current, LoopAction::Resume, "Resumed."),
            // The model's request is put to the person as an approval before
            // it gets here; a step with an outside effect needs the person's
            // own confirmation, which only a client's command carries.
            Control::Rerun {
                step,
                item,
                with_stale,
            } => (
                LoopState {
                    run: self.loops.last_run_id(),
                    ..LoopState::default()
                },
                LoopAction::Rerun {
                    step,
                    item,
                    with_stale,
                    confirm: false,
                },
                "Running the step again: the steps that read its results stay as they were and are marked stale.",
            ),
        };
        let command = LoopCommand {
            session_id: self.id,
            request_id: format!("loop-tool-{}", Uuid::new_v4()),
            against,
            action,
        };
        match self.run_command(command).await {
            Some(Ok(())) => Ok(done.into()),
            Some(Err(why)) => Err(why),
            None => Err("the command was not taken".into()),
        }
    }
}
