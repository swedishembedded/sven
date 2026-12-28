// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What a surface is, and so what stays the same through every rebuild of
//! its session: [`SessionOptions`].

use std::sync::Arc;

use sven_bootstrap::{Config, RuntimeContext};
use sven_machines::AgentEvent;
use sven_model_drivers::ModelConfig;
use sven_tool_api::PermissionRequester;
use sven_vocab::{AgentMode, ApprovalMode};
use tokio::sync::mpsc;

use sven_bootstrap::session_handles::HumanGateResponder;
use sven_tools_agent::QuestionRequest;
use tokio::sync::{oneshot, Mutex};

/// The slot a turn's abort sender is parked in; taking it interrupts the
/// model call in flight.
pub type AbortSlot = Arc<Mutex<Option<oneshot::Sender<()>>>>;

/// Who answers a session's questions and approvals.
pub enum Gates {
    /// Nobody is there: every question is answered at once with
    /// [`NO_USER_ANSWER`](sven_tool_api::NO_USER_ANSWER), and no approval is
    /// given on anyone's behalf. A headless run.
    Unattended,
    /// A person at a modal: each question and approval is a
    /// [`QuestionRequest`] on this channel, and the model's `ask_question`
    /// tool asks through it too. The TUI.
    Modal(mpsc::Sender<QuestionRequest>),
    /// A host that answers each gate itself, with the gated call and its
    /// capability in hand. An ACP server answering its client.
    Host(HumanGateResponder),
}

/// What a surface is, and so what stays the same through every rebuild of
/// its session.
pub struct SessionOptions {
    /// The configuration the session is built from.
    pub config: Arc<Config>,
    /// The project the session works in, and what was found about it.
    pub runtime: RuntimeContext,
    /// Whether a person approves each call that is not read-only.
    pub approval: ApprovalMode,
    /// Who answers questions and approvals.
    pub gates: Gates,
    /// Where the session's events go. Every build of the session - the
    /// first and each rebuild - sends here, so the receiver outlives them.
    pub events: mpsc::Sender<AgentEvent>,
    /// Whether an MCP server that needs it may open a browser to sign in.
    /// Off for a run nobody is watching.
    pub allow_interactive_oauth: bool,
    /// How long to wait, in milliseconds, for MCP tools before the session
    /// starts. `None` does not wait.
    pub wait_for_mcp_tools_ms: Option<u64>,
    /// Asks the surface's host before a tool whose policy is `Ask` runs.
    pub permission_requester: Option<Arc<dyn PermissionRequester>>,
    /// Where the turn executor parks the sender that interrupts the model
    /// call in flight.
    pub abort_slot: Option<AbortSlot>,
    /// How every request of the session (and of the children it starts) is
    /// sampled, and whether the sampled token ids and log-probabilities are
    /// asked for. The default sets no control and asks for nothing.
    pub decoding: sven_turn::Decoding,
    /// The conversation's journal (`sven-journal`): when set, every build
    /// of the session records what it does there - the person's messages it
    /// is given and the completed parts of its event stream - before the
    /// surface sees them.
    pub journal: Option<sven_journal::Journal>,
    /// Where `automatic` diagnostics submit each revision of the
    /// conversation's report (`docs/guides/diagnostics.md`); without one the
    /// report stays a draft beside the journal.
    pub diagnostics_submitter: Option<Arc<dyn sven_diagnostics::Submitter>>,
    /// Test seam: the provider to run on instead of the one the model
    /// configuration names. See `ProviderFactory`.
    pub(crate) provider_factory: Option<ProviderFactory>,
    /// The conversation's loop that the session's `loop` tool works on
    /// (SL-SPEC-014 PRO-6); the tool answers a plan call with why when there
    /// is none.
    pub conversation_loop: Option<Arc<dyn sven_bootstrap::loop_tool::ConversationLoop>>,
}

/// Test seam: maps a session's model and permissions to a concrete provider.
///
/// Production leaves it unset and the session builds its provider from the
/// model configuration. Tests inject distinguishable mock providers to assert
/// that a model or mode change actually re-drives the kernel through the
/// intended one.
pub(crate) type ProviderFactory = Box<
    dyn Fn(&ModelConfig, AgentMode) -> Option<Box<dyn sven_model::ModelProvider>> + Send + Sync,
>;

impl SessionOptions {
    /// A surface with nobody to ask, under auto approval: the options every
    /// other surface starts from. The session's background commands are
    /// held here, so they run on through every rebuild of it (a model or
    /// mode change) and end with the surface.
    #[must_use]
    pub fn new(
        config: Arc<Config>,
        mut runtime: RuntimeContext,
        events: mpsc::Sender<AgentEvent>,
    ) -> Self {
        runtime
            .background_jobs
            .get_or_insert_with(|| Arc::new(sven_tool_api::jobs::JobTable::new()));
        Self {
            config,
            runtime,
            approval: ApprovalMode::Auto,
            gates: Gates::Unattended,
            events,
            allow_interactive_oauth: true,
            wait_for_mcp_tools_ms: None,
            permission_requester: None,
            abort_slot: None,
            decoding: sven_turn::Decoding::default(),
            journal: None,
            diagnostics_submitter: None,
            conversation_loop: None,
            provider_factory: None,
        }
    }
}
