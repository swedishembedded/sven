// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent follow a
// plan inside the conversation a person works in, for its clients. If your
// team needs expertise in agent workflows that run on a person's own
// computer then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The seam between a session's task and the host of its conversation's
//! loop (SL-SPEC-014 PRO-6, TRM-8).
//!
//! The terminal gives each conversation a loop host of its own, the one the
//! connected host has, running in this process with the conversation's local
//! journal and no account. The code that does it lives above this crate; the
//! session task knows only this seam: it gives the host what the session
//! has (the journal, where to tell the surface, the model and the goal as the
//! session stands), takes the loop's prompts as notices that start turns,
//! and tells the host what the session does.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sven_bootstrap::loop_tool::ConversationLoop;
use sven_control::loops::LoopAction;
use sven_machines::AgentEvent;
use sven_vocab::goal::Goal;
use sven_vocab::Notice;
use tokio::sync::mpsc;

/// The model the session runs on now, for the loop's runs; the session task
/// keeps it current across a change of model.
pub type ProviderSlot = Arc<Mutex<Option<Arc<dyn sven_model::ModelProvider>>>>;

/// The session's standing goal as it last stood, which a loop checks before
/// it starts (a thread has one driver).
pub type GoalSlot = Arc<Mutex<Option<Goal>>>;

/// What a session gives the loop host of its conversation.
pub struct LoopSeed {
    /// The conversation's id.
    pub conversation: String,
    /// The conversation's journal: the host's facts are written there.
    pub journal: sven_journal::Journal,
    /// Where the host tells the surface what its runs do and what it
    /// records of the loop.
    pub events: mpsc::Sender<AgentEvent>,
    /// The directory the session works in: a run works there too.
    pub workspace: PathBuf,
    pub config: Arc<sven_bootstrap::Config>,
    pub provider: ProviderSlot,
    pub goal: GoalSlot,
}

/// What the session task does with its conversation's loop host.
#[async_trait]
pub trait LoopHostHandle: Send + Sync {
    /// The conversation's loop as the model's `loop` tool reaches it.
    fn port(&self) -> Arc<dyn ConversationLoop>;

    /// What the next requests say of the loop (AWR-2).
    fn block(&self) -> sven_turn::SharedLoopBlock;

    /// An event of the session, for the loop's turn in flight and the end of
    /// every turn.
    fn observe(&self, event: &AgentEvent);

    /// The person wrote to the conversation: the loop's next prompt says so.
    fn person_wrote(&self);

    /// A person's loop command, carried out once; how it went.
    async fn command(&self, action: LoopAction) -> Result<(), String>;
}

/// What the host asks of the session.
#[derive(Debug)]
pub enum LoopCall {
    /// A loop prompt starts a turn: given to the session as the host's words
    /// (`SessionController::notify`, with a turn).
    Prompt(Notice),
    /// Stop the turn that runs, as the person's stop key does (UNB-3).
    Stop,
}

/// A host and what it asks the session to do.
pub struct LoopLink {
    pub host: Arc<dyn LoopHostHandle>,
    pub calls: mpsc::UnboundedReceiver<LoopCall>,
}

/// Opens the loop host of a conversation; a surface that has none leaves it
/// out of its launch.
#[derive(Clone)]
pub struct LoopHosting(pub Arc<dyn Fn(LoopSeed) -> Option<LoopLink> + Send + Sync>);

impl std::fmt::Debug for LoopHosting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoopHosting")
    }
}
