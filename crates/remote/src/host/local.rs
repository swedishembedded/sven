// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent follow a
// plan inside the conversation a person works in, for its clients. If your
// team needs expertise in agent workflows that run on a person's own
// computer then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The loop host of a terminal's conversation (SL-SPEC-014 TRM-8, LOC-1): the
//! host a connected computer runs, with the conversation's local journal and
//! no account.
//!
//! It is the same code: a [`LocalSeat`] is the session actor's place for a
//! conversation that lives in this process. Its model is the session's, a
//! run's events go to the terminal's model, a step's tools and approvals
//! are the run's own (no server decides them), and nothing of the loop goes
//! to a server. A loop prompt is handed to the session task as a notice
//! that starts a turn; the session task tells the host what the session
//! does, and the host answers the loop when the turn ends.

use std::collections::VecDeque;
use std::sync::Arc;

use async_trait::async_trait;
use sven_bootstrap::loop_tool::ConversationLoop;
use sven_control::loops::{LoopAction, LoopCommand, LoopState};
use sven_control::ControlEvent;
use sven_frontend::loop_hosting::{
    GoalSlot, LoopCall, LoopHostHandle, LoopLink, LoopSeed, ProviderSlot,
};
use sven_journal::Journal;
use sven_machines::AgentEvent;
use sven_sdk::TokenPrices;
use sven_vocab::goal::Goal;
use sven_vocab::loop_plan::LoopFact;
use sven_vocab::Notice;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use super::loop_port::{ConversationLoops, Porting};
use super::loop_run::keep::Keeper;
use super::loop_run::{Forward, RunContext};
use super::loop_turns::Turning;
use super::loops::package::Package;
use super::loops::{Commanding, LoopHost, LoopSeat, Revising};
use super::router::Activity;
use super::upload::Upload;
use crate::sessions::{KeptLoop, SessionStore};

/// What the session task and the person's commands ask of the actor.
enum Local {
    Command(LoopAction, oneshot::Sender<Result<(), String>>),
    Event(Box<AgentEvent>),
    PersonWrote,
}

/// What reaches the terminal, in the order it was said.
enum Out {
    Fact(LoopFact),
    Event(Box<AgentEvent>),
}

/// The host of one conversation's loop, as the session task holds it.
struct LocalHandle {
    calls: mpsc::UnboundedSender<Local>,
    port: Arc<ConversationLoops>,
    block: sven_turn::SharedLoopBlock,
}

#[async_trait]
impl LoopHostHandle for LocalHandle {
    fn port(&self) -> Arc<dyn ConversationLoop> {
        self.port.clone()
    }

    fn block(&self) -> sven_turn::SharedLoopBlock {
        self.block.clone()
    }

    fn observe(&self, event: &AgentEvent) {
        let _ = self.calls.send(Local::Event(Box::new(event.clone())));
    }

    fn person_wrote(&self) {
        let _ = self.calls.send(Local::PersonWrote);
    }

    async fn command(&self, action: LoopAction) -> Result<(), String> {
        let (reply, answer) = oneshot::channel();
        self.calls
            .send(Local::Command(action, reply))
            .map_err(|_| "the conversation has ended".to_string())?;
        answer
            .await
            .map_err(|_| "the conversation ended before the command did".to_string())?
    }
}

/// Opens the loop host of the conversation `seed` names, kept in `store`.
/// None when the conversation's id is not one a loop can be kept under.
#[must_use]
pub fn open_local(seed: LoopSeed, store: SessionStore) -> Option<LoopLink> {
    let id = Uuid::parse_str(&seed.conversation).ok()?;
    let revisions = Arc::default();
    let loops = LoopHost::new(id, Arc::clone(&revisions));
    let activity = Arc::new(Activity::default());
    let port = Arc::new(ConversationLoops {
        session_id: id,
        calls: loops.calls.clone(),
        desk: Arc::clone(&loops.desk),
        revisions,
        activity: Arc::clone(&activity),
    });
    let block = loops.block.clone();
    let (calls, inbox) = mpsc::unbounded_channel();
    let (notices_tx, notices) = mpsc::unbounded_channel();
    let (out, out_rx) = mpsc::unbounded_channel();
    // A run reports its events as it would to a server's uploader: here they
    // are the terminal's own.
    let (uploads, uploads_rx) = mpsc::channel(256);
    tokio::spawn(to_surface(uploads_rx, out.clone()));
    tokio::spawn(deliver(out_rx, seed.events.clone()));
    let actor = LocalSeat {
        id,
        journal: seed.journal,
        workspace: seed.workspace,
        config: seed.config,
        store,
        provider: seed.provider,
        goal: seed.goal,
        loops,
        activity,
        uploads,
        out,
        notices: notices_tx,
        working: false,
        held: VecDeque::new(),
    };
    tokio::spawn(actor.run(inbox));
    Some(LoopLink {
        host: Arc::new(LocalHandle { calls, port, block }),
        calls: notices,
    })
}

/// Turns what a run uploads into what the terminal shows: its harness
/// events. The journal stays on this computer.
async fn to_surface(mut uploads: mpsc::Receiver<Upload>, out: mpsc::UnboundedSender<Out>) {
    while let Some(upload) = uploads.recv().await {
        if let Upload::Event(event) = upload {
            if let ControlEvent::Session { event, .. } = *event {
                let _ = out.send(Out::Event(Box::new(event)));
            }
        }
    }
}

/// Hands the terminal what the host says, one at a time, in order.
async fn deliver(mut out: mpsc::UnboundedReceiver<Out>, events: mpsc::Sender<AgentEvent>) {
    while let Some(next) = out.recv().await {
        let event = match next {
            Out::Fact(fact) => AgentEvent::LoopFact(fact),
            Out::Event(event) => *event,
        };
        if events.send(event).await.is_err() {
            return;
        }
    }
}

/// A conversation of this terminal, as the loop host's seat.
struct LocalSeat {
    id: Uuid,
    journal: Journal,
    workspace: std::path::PathBuf,
    config: Arc<sven_bootstrap::Config>,
    store: SessionStore,
    provider: ProviderSlot,
    goal: GoalSlot,
    loops: LoopHost,
    activity: Arc<Activity>,
    uploads: mpsc::Sender<Upload>,
    out: mpsc::UnboundedSender<Out>,
    /// Loop prompts for the session task.
    notices: mpsc::UnboundedSender<LoopCall>,
    /// A turn runs in the session (the person's or the loop's): a prompt
    /// waits for its end.
    working: bool,
    held: VecDeque<Notice>,
}

impl LocalSeat {
    async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Local>) {
        loop {
            tokio::select! {
                message = inbox.recv() => match message {
                    Some(message) => self.handle(message).await,
                    None => break,
                },
                Some(ended) = self.loops.superseded_rx.recv() => self.loop_superseded(ended).await,
                Some(call) = self.loops.calls_rx.recv() => self.loop_call(call).await,
                Some(turn) = self.loops.turns_rx.recv() => self.loop_turn_requested(turn).await,
            }
        }
        self.loops.end().await;
    }

    async fn handle(&mut self, message: Local) {
        match message {
            Local::Command(action, reply) => {
                let _ = reply.send(self.command(action).await);
                self.refresh_loop_block().await;
            }
            Local::PersonWrote => {
                self.loops.person_wrote();
                self.refresh_loop_block().await;
            }
            Local::Event(event) => self.observe(&event).await,
        }
    }

    /// A command of the person, made against the state the person sees now:
    /// a terminal shows the plan as it stands, so a command is never stale.
    async fn command(&mut self, action: LoopAction) -> Result<(), String> {
        let mut against: LoopState = self.loops.state();
        if matches!(action, LoopAction::Rerun { .. }) {
            against.run = self.loops.last_run_id();
        }
        let command = LoopCommand {
            session_id: self.id,
            request_id: format!("terminal-{}", Uuid::new_v4()),
            against,
            action,
        };
        self.run_command(command)
            .await
            .unwrap_or_else(|| Err("the command was not taken".into()))
    }

    /// An event of the session: the loop's turn takes note of it, and a turn
    /// that ended lets the next held prompt go.
    async fn observe(&mut self, event: &AgentEvent) {
        self.loops.note_turn(event);
        match event {
            AgentEvent::TurnComplete | AgentEvent::Aborted { .. } => {
                let stopped = matches!(event, AgentEvent::Aborted { .. });
                self.working = false;
                self.loops.settle_turn(stopped);
                self.refresh_loop_block().await;
                if let Some(notice) = self.held.pop_front() {
                    self.give(notice);
                }
            }
            AgentEvent::TextDelta(_)
            | AgentEvent::ThinkingDelta(_)
            | AgentEvent::ToolCallStarted(_) => self.working = true,
            _ => {}
        }
    }

    /// The loop's prompt goes to the session, which starts the turn.
    fn give(&mut self, notice: Notice) {
        self.loops.turn = self.loops.turn_next.take();
        self.loops.desk.begin_turn();
        self.working = true;
        if self.notices.send(LoopCall::Prompt(notice)).is_err() {
            self.working = false;
            self.loops
                .abandon_turn("the session ended before the turn began");
        }
    }
}

#[async_trait]
impl LoopSeat for LocalSeat {
    fn id(&self) -> Uuid {
        self.id
    }

    fn loops(&self) -> &LoopHost {
        &self.loops
    }

    fn loops_mut(&mut self) -> &mut LoopHost {
        &mut self.loops
    }

    async fn journal(&mut self) -> Option<Journal> {
        Some(self.journal.clone())
    }

    async fn journal_due(&mut self) {}

    fn current_goal(&self) -> Option<Goal> {
        self.goal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn say(&self, line: &str) {
        tracing::debug!("{line}");
    }

    fn tell(&self, fact: LoopFact) {
        let _ = self.out.send(Out::Fact(fact));
    }

    fn conversation_dir(&self) -> anyhow::Result<std::path::PathBuf> {
        Ok(self.workspace.clone())
    }

    fn engine(&self, package: Option<&Package>) -> anyhow::Result<sven_sdk::Engine> {
        let provider = self
            .provider
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or_else(|| anyhow::anyhow!("the session has no model yet"))?;
        super::loops::seat::build_engine(
            (*self.config).clone(),
            package,
            provider,
            self.workspace.clone(),
        )
    }

    fn token_prices(&self) -> Option<TokenPrices> {
        let provider = self
            .provider
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()?;
        super::loops::revise::declared_prices(&self.config, provider.name(), provider.model_name())
    }

    fn run_context(&self, journal: Journal, keeper: &Keeper) -> anyhow::Result<RunContext> {
        Ok(RunContext {
            workspace: self.workspace.clone(),
            journal,
            forward: Forward {
                session_id: self.id,
                uploads: self.uploads.clone(),
                activity: Arc::clone(&self.activity),
                versions: None,
                superseded: self.loops.superseded.clone(),
                approvals: None,
                journals: None,
                turns: self.loops.turn_source(),
            },
            keeper: keeper.clone(),
            token_prices: LoopSeat::token_prices(self),
        })
    }

    fn keeper_for(&self, kept: KeptLoop) -> Keeper {
        Keeper::new(
            self.store.clone(),
            self.id,
            kept,
            Arc::clone(&self.loops.kept_written),
        )
    }

    fn chosen_model_name(&self) -> Option<String> {
        self.provider
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .map(|provider| provider.model_name().to_string())
    }

    async fn stop_running(&mut self) -> bool {
        self.notices.send(LoopCall::Stop).is_ok() && self.working
    }

    async fn start_loop_turn(&mut self, notice: Notice) {
        if self.working {
            self.held.push_back(notice);
        } else {
            self.give(notice);
        }
    }
}
