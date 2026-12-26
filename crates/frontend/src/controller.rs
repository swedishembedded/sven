// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The one controller of a session's lifecycle.
//!
//! Every surface that runs a conversation - the interactive TUI, the headless
//! runner, the ACP server - needs the same few things done the same way: a
//! kernel session assembled from the configuration, its events streamed out,
//! its questions and approvals answered by whoever the surface has for that,
//! the conversation carried over when the mode or the model changes, and the
//! session closed. [`SessionController`] does them, and is the only code
//! outside `sven-bootstrap` that assembles a [`RuntimeBuilder`]: a surface
//! describes what it is ([`SessionOptions`]: where its questions go, whether
//! a person approves calls, what the project is) and what it wants to run
//! ([`SessionSpec`]: the machine, the permissions, the model), and renders
//! the [`AgentEvent`]s that come back.
//!
//! The verbs are the SDK's lifecycle ones - open, send, change, suspend,
//! close - over a session that stays alive between turns, which an
//! interactive surface needs and the SDK's per-turn `Agent` deliberately does
//! not keep.
//!
//! Swedish Embedded AB implements session control for agent frontends for
//! its clients. If your team needs expertise in running one agent session
//! behind a terminal, an editor and a pipeline alike then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Weak};

use anyhow::Context as _;
use sven_bootstrap::session_handles::{HumanGateResponder, RuntimeHandle};
use sven_bootstrap::{Config, KernelAgentSession, McpManager, RuntimeBuilder, RuntimeContext};
use sven_machines::AgentEvent;
use sven_mcp_client::McpEvent;
use sven_model::{ContentPart, Message};
use sven_model_drivers::ModelConfig;
use sven_tool_api::PermissionRequester;
use sven_tools_agent::QuestionRequest;
use sven_vocab::{AgentMode, ApprovalMode};
use tokio::sync::{mpsc, oneshot, Mutex};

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

/// How long a session whose first message can come at once waits for its MCP
/// servers to list their tools, so the first answer can already use them. It
/// waits no longer than the slowest answer; a server slower than this still
/// reaches the session once it lists them.
pub const MCP_TOOLS_WAIT_MS: u64 = 20_000;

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
            provider_factory: None,
        }
    }
}

/// What a session runs: which machine, under which permissions, on which
/// model. Changing any of them is a rebuild of the session.
#[derive(Clone, Debug)]
pub struct SessionSpec {
    /// The kernel machine, by its name in the mode registry.
    pub machine: String,
    /// The permissions the session runs under: `Plan` and `Research` forbid
    /// writing.
    pub permissions: AgentMode,
    /// The model.
    pub model: ModelConfig,
}

impl SessionSpec {
    /// The session `mode` names, on `model`.
    #[must_use]
    pub fn for_mode(mode: AgentMode, model: ModelConfig) -> Self {
        Self {
            machine: machine_for(mode).to_string(),
            permissions: mode,
            model,
        }
    }

    /// This session with `mode` and `model` where given.
    #[must_use]
    fn with_changes(&self, mode: Option<AgentMode>, model: Option<ModelConfig>) -> Self {
        let mut spec = match mode {
            Some(mode) => Self::for_mode(mode, self.model.clone()),
            None => self.clone(),
        };
        if let Some(model) = model {
            spec.model = model;
        }
        spec
    }

    /// Whether running `other` takes a different kernel: another machine,
    /// other permissions, or another provider, model or endpoint. A model
    /// that differs only in its limits does not.
    fn needs_rebuild_for(&self, other: &Self) -> bool {
        self.machine != other.machine
            || self.permissions != other.permissions
            || self.model.provider != other.model.provider
            || self.model.name != other.model.name
            || self.model.base_url != other.model.base_url
    }
}

/// The kernel machine that runs `mode`: the reactive `agent` machine drives
/// every coding-oriented mode, and what tells `plan` and `research` apart from
/// `agent` is their permissions.
#[must_use]
pub fn machine_for(mode: AgentMode) -> &'static str {
    match mode {
        AgentMode::Agent | AgentMode::Plan | AgentMode::Research => "agent",
    }
}

pub use crate::types::{RequestError, SubmitError};

/// The diagnostic fork of a session opened with `options` running `spec`,
/// recording into `journal`: it analyses with the session's own model
/// (DIA-8). `None` when diagnostics are off or that model cannot be built.
pub(crate) fn diagnostician_for(
    options: &SessionOptions,
    spec: &SessionSpec,
    journal: &sven_journal::Journal,
) -> Option<Arc<crate::diagnostics::Diagnostician>> {
    let mode = options.config.diagnostics.mode;
    if mode == sven_diagnostics::DiagnosticsMode::Off {
        return None;
    }
    let factory = options.provider_factory.as_ref();
    let model = factory
        .and_then(|factory| factory(&spec.model, spec.permissions))
        .map(Arc::from)
        .or_else(|| {
            sven_bootstrap::model_provider::unprobed(&spec.model)
                .map_err(|e| tracing::warn!("diagnostics: the model cannot be built: {e:#}"))
                .ok()
        })?;
    let mut diagnosis = sven_diagnostics::Diagnosis::new(journal.clone(), model, mode)
        .with_limits(options.config.agent.turn_limits());
    if let Some(submitter) = &options.diagnostics_submitter {
        diagnosis = diagnosis.with_submitter(Arc::clone(submitter));
    }
    Some(crate::diagnostics::Diagnostician::new(diagnosis))
}

/// A live session and everything needed to rebuild it.
///
/// Dropping it shuts the session down.
pub struct SessionController {
    options: SessionOptions,
    spec: SessionSpec,
    session: KernelAgentSession,
    /// The one MCP manager, kept across rebuilds so its connections - and
    /// the servers the agent added - survive a change of mode or model.
    mcp: Arc<McpManager>,
    /// The current session's registry, which [`Self::follow_mcp_tools`]
    /// keeps current: swapped on every rebuild, held weakly so following it
    /// never keeps a closed session alive.
    live_registry: Arc<std::sync::Mutex<Weak<sven_tool_registry::ToolRegistry>>>,
    /// The session's standing goal as its kernel last announced it, so that
    /// a rebuild (a change of mode or model) puts it back into the new
    /// kernel instead of losing it.
    goal: Arc<std::sync::Mutex<Option<sven_vocab::goal::Goal>>>,
}

impl SessionController {
    /// Opens a session running `spec`, seeded with `history`.
    ///
    /// Returns the MCP event receiver beside it: the session's MCP manager
    /// reports server events there, for a surface that shows them.
    ///
    /// # Errors
    ///
    /// The kernel session cannot be built.
    pub async fn open(
        options: SessionOptions,
        spec: SessionSpec,
        history: Vec<Message>,
    ) -> anyhow::Result<(Self, mpsc::Receiver<McpEvent>)> {
        let (session, mcp_events) = assemble(&options, &spec, history, None).await?;
        let mcp = session.mcp_manager();
        let live_registry = Arc::new(std::sync::Mutex::new(Arc::downgrade(
            &session.tool_registry(),
        )));
        let controller = Self {
            options,
            spec,
            session,
            mcp,
            live_registry,
            goal: Arc::default(),
        };
        controller.watch_goal();
        Ok((controller, mcp_events))
    }

    /// Keeps [`Self::goal`]'s slot current from the session's announcements,
    /// until the session ends.
    fn watch_goal(&self) {
        let mut observed = self.session.handle().subscribe_observations();
        let slot = Arc::clone(&self.goal);
        tokio::spawn(async move {
            loop {
                match observed.recv().await {
                    Ok(AgentEvent::GoalUpdated(update)) => {
                        *slot
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner) = update.goal;
                    }
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }

    /// The session's standing goal as it last stood.
    #[must_use]
    pub fn current_goal(&self) -> Option<sven_vocab::goal::Goal> {
        self.goal
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Keeps the session's MCP tools current: whenever a server connects,
    /// lists changed tools or goes away, the session's registry - the
    /// rebuilt one's, after a change of mode or model - takes the manager's
    /// tools, held to the configuration's `tools.only` / `tools.disabled`.
    /// It follows the manager's count of changes, which it reads without
    /// ever holding the manager up and which no slow notice queue can make
    /// it miss. For a surface that shows no MCP events of its own. Ends with
    /// the manager; holds the manager and the registry only weakly, so it
    /// never keeps a closed session alive.
    pub fn follow_mcp_tools(&self) {
        let mut changes = self.mcp.tool_changes();
        // A change between the session's build and this subscription is
        // seen too: the first pass always refreshes.
        changes.mark_changed();
        let mcp = Arc::downgrade(&self.mcp);
        let live_registry = Arc::clone(&self.live_registry);
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let Some(mcp) = mcp.upgrade() else { return };
                let tools = mcp.tools().await;
                drop(mcp);
                let registry = live_registry
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .upgrade();
                let Some(registry) = registry else { return };
                registry.replace_mcp_tools(
                    tools
                        .into_iter()
                        .map(|tool| Arc::new(tool) as Arc<dyn sven_tool_api::Tool>)
                        .collect(),
                );
            }
        });
    }

    /// What the session runs now.
    #[must_use]
    pub fn spec(&self) -> &SessionSpec {
        &self.spec
    }

    /// What the session was opened with.
    #[must_use]
    pub fn options(&self) -> &SessionOptions {
        &self.options
    }

    /// A provider for a request beside the conversation (a title), built for
    /// the session's own model the way the session builds its own: nothing
    /// a person writes goes to a provider they did not configure.
    ///
    /// # Errors
    /// When the configured model's provider cannot be built.
    pub fn side_model(&self) -> anyhow::Result<Arc<dyn sven_model::ModelProvider>> {
        if let Some(provider) = self
            .options
            .provider_factory
            .as_ref()
            .and_then(|factory| factory(&self.spec.model, self.spec.permissions))
        {
            return Ok(Arc::from(provider));
        }
        sven_bootstrap::model_provider::unprobed(&self.spec.model)
    }

    /// Replaces the session with one running `spec`, carrying the
    /// conversation so far and the MCP servers. Never while a turn runs: the
    /// turn would be left waiting on the old session.
    ///
    /// # Errors
    ///
    /// The kernel session cannot be built; the old one is kept.
    pub async fn rebuild(&mut self, spec: SessionSpec) -> anyhow::Result<()> {
        let history = self.session.history_snapshot();
        self.rebuild_with(spec, history).await
    }

    async fn rebuild_with(
        &mut self,
        spec: SessionSpec,
        history: Vec<Message>,
    ) -> anyhow::Result<()> {
        let (session, _mcp_events) =
            assemble(&self.options, &spec, history, Some(Arc::clone(&self.mcp))).await?;
        *self
            .live_registry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Arc::downgrade(&session.tool_registry());
        self.session = session;
        self.spec = spec;
        // The goal is session state outside the conversation: the new kernel
        // gets it back (an active one paused, as after any restart).
        self.watch_goal();
        if let Some(goal) = self.current_goal() {
            let restore = sven_vocab::goal::GoalCommand::Restore {
                goal: Box::new(goal),
            };
            let event = sven_hsm::Event::Goal {
                command: restore,
                awaits_answer: false,
            };
            self.session.handle().sink().emit(event).await;
        }
        Ok(())
    }

    /// Posts `text` as the user's next message, under `mode` and `model`
    /// where given. A mode or model that takes a different kernel rebuilds
    /// the session first, with the conversation so far.
    ///
    /// # Errors
    ///
    /// [`SubmitError::Rebuild`] when the rebuild fails, and
    /// [`SubmitError::QueueClosed`] when the session is over.
    pub async fn submit(
        &mut self,
        text: String,
        mode: Option<AgentMode>,
        model: Option<ModelConfig>,
    ) -> Result<(), SubmitError> {
        let target = self.spec.with_changes(mode, model);
        if self.spec.needs_rebuild_for(&target) {
            self.rebuild(target).await.map_err(SubmitError::Rebuild)?;
        } else {
            self.spec = target;
        }
        self.post(text).await
    }

    /// [`Self::submit`] over a conversation the surface has edited: the next
    /// turn sees exactly `messages`, whether they seed the live session or the
    /// rebuilt one.
    ///
    /// # Errors
    ///
    /// As [`Self::submit`].
    pub async fn resubmit(
        &mut self,
        messages: Vec<Message>,
        text: String,
        mode: Option<AgentMode>,
        model: Option<ModelConfig>,
    ) -> Result<(), SubmitError> {
        self.journal_fork(&messages).await;
        let target = self.spec.with_changes(mode, model);
        if self.spec.needs_rebuild_for(&target) {
            self.rebuild_with(target, messages)
                .await
                .map_err(SubmitError::Rebuild)?;
        } else {
            self.spec = target;
            self.session.seed_history(messages);
        }
        self.post(text).await
    }

    /// [`Self::submit`] of a message with content beyond text (an image the
    /// person attached): `parts` become the user's next message, after the
    /// conversation so far. The kernel's user message carries text alone, so
    /// the message is seeded into the conversation and an empty text drives
    /// the turn, which appends no second message for it.
    ///
    /// # Errors
    ///
    /// As [`Self::submit`].
    pub async fn submit_parts(
        &mut self,
        parts: Vec<ContentPart>,
        mode: Option<AgentMode>,
        model: Option<ModelConfig>,
    ) -> Result<(), SubmitError> {
        self.journal_parts(&parts).await;
        let mut messages = self.history();
        messages.push(Message::user_with_parts(parts));
        self.resubmit(messages, String::new(), mode, model).await
    }

    /// Posts `text` as the user's next message to the session as it is.
    ///
    /// # Errors
    ///
    /// [`SubmitError::QueueClosed`] when the session is over.
    pub async fn post(&self, text: String) -> Result<(), SubmitError> {
        if !text.is_empty() {
            self.journal_user(text.clone()).await;
        }
        if self.session.send_user_message(text).await {
            Ok(())
        } else {
            Err(SubmitError::QueueClosed)
        }
    }

    /// Records the person's message in the journal, before the turn that
    /// answers it records anything; unless the writer that relayed it (a
    /// server) recorded it already.
    async fn journal_user(&self, text: String) {
        if let Some(journal) = &self.options.journal {
            if journal.person_message_relayed(&text) {
                return;
            }
            let body = sven_journal::Body::message(sven_journal::Role::User, text);
            crate::journal::record_body(journal, body).await;
        }
    }

    /// Records a message with content beyond text: its words, and each
    /// image or sound (its data URL, which the journal stores by digest). An
    /// image alone is a message too.
    async fn journal_parts(&self, parts: &[ContentPart]) {
        let Some(journal) = &self.options.journal else {
            return;
        };
        let mut words = Vec::new();
        let mut attachments = Vec::new();
        for part in parts {
            match part {
                ContentPart::Text { text } => words.push(text.as_str()),
                ContentPart::Image { image_url: url, .. }
                | ContentPart::Audio { audio_url: url, .. } => {
                    attachments.push(sven_journal::Content::text(url.clone()));
                }
            }
        }
        let words = words.join("\n");
        if (words.is_empty() && attachments.is_empty()) || journal.person_message_relayed(&words) {
            return;
        }
        let body = sven_journal::Body::Message {
            role: sven_journal::Role::User,
            content: sven_journal::Content::text(words),
            reasoning: None,
            attachments,
        };
        crate::journal::record_body(journal, body).await;
    }

    /// Forks the journal's thread when the surface edited the conversation:
    /// `messages` does not continue it (a message was edited, a reply is
    /// regenerated, the conversation branches from an earlier point). The
    /// new thread keeps the messages both share; the session's journal, and
    /// every build's event stream, goes on there. System messages are not
    /// conversation entries, and a message is compared by its role and
    /// content alone.
    async fn journal_fork(&self, messages: &[Message]) {
        let Some(journal) = &self.options.journal else {
            return;
        };
        let said = |m: &&Message| m.role != sven_model::Role::System;
        let key = |m: &Message| serde_json::to_value((&m.role, &m.content)).ok();
        let history: Vec<Message> = self.history();
        let before: Vec<&Message> = history.iter().filter(said).collect();
        let after: Vec<&Message> = messages.iter().filter(said).collect();
        let kept = before
            .iter()
            .zip(&after)
            .take_while(|(a, b)| key(a) == key(b))
            .count();
        if kept == before.len() {
            return;
        }
        let journal = journal.clone();
        crate::journal::record(move || journal.fork(kept).map(drop)).await;
    }

    /// Steers the turn in flight with the person's `text` (and the files at
    /// `attachments`): delivered at its next safe point, between steps,
    /// never cutting it off. A wait on a background job is such a point: it
    /// returns now, so the agent hears them while the job runs on. `false`
    /// when the session is over.
    pub async fn steer(&self, text: String, attachments: Vec<String>) -> bool {
        let steered = self.session.steer(text, attachments).await;
        if let Some(jobs) = &self.options.runtime.background_jobs {
            jobs.person_wrote();
        }
        steered
    }

    /// Interrupts the turn in flight. `false` when the session is over.
    pub async fn cancel(&self) -> bool {
        self.session.cancel().await
    }

    /// Stops one tool call of the turn in flight, by the model's id for it:
    /// it is answered as cancelled and the turn goes on. `false` when no such
    /// call is running.
    #[must_use]
    pub fn cancel_tool(&self, call_id: &str) -> bool {
        self.session.cancel_tool(call_id)
    }

    /// Compacts the conversation now: it is summarised, `ContextCompacted`
    /// carries the notes, and the answer ends with `TurnComplete`. A turn
    /// running is not interrupted and nothing is queued (a warning says so).
    ///
    /// # Errors
    ///
    /// [`RequestError::QueueClosed`] when the session is over.
    pub async fn compact(&self) -> Result<(), RequestError> {
        if self.session.compact().await {
            Ok(())
        } else {
            Err(RequestError::QueueClosed)
        }
    }

    /// Tells the conversation something the host says: it is recorded as a
    /// notice, never as the person's message, and a turn answers it only when
    /// `start_turn` is set. Post it at rest: a turn already running leaves it
    /// unrecorded.
    ///
    /// # Errors
    ///
    /// [`RequestError::QueueClosed`] when the session is over.
    pub async fn notify(
        &self,
        notice: sven_vocab::Notice,
        start_turn: bool,
    ) -> Result<(), RequestError> {
        if self.session.notify(notice, start_turn).await {
            Ok(())
        } else {
            Err(RequestError::QueueClosed)
        }
    }

    /// Hands `command` to the session's standing goal. `awaits_answer`: the
    /// person waits for an answer to it - the surface sent it with no answer
    /// open. The answer is a `GoalUpdated` event, ended with `TurnComplete`
    /// when the person waits for it (at once, or when the work it started
    /// comes to rest); a command sent while an answer is open never starts
    /// work and ends nothing.
    ///
    /// # Errors
    ///
    /// [`RequestError::QueueClosed`] when the session is over.
    pub async fn goal(
        &self,
        command: sven_vocab::goal::GoalCommand,
        awaits_answer: bool,
    ) -> Result<(), RequestError> {
        let event = sven_hsm::Event::Goal {
            command,
            awaits_answer,
        };
        if self.session.handle().sink().emit(event).await {
            Ok(())
        } else {
            Err(RequestError::QueueClosed)
        }
    }

    /// Replaces the conversation with `messages`, for the next turn.
    pub fn seed_history(&self, messages: Vec<Message>) {
        self.session.seed_history(messages);
    }

    /// The conversation so far.
    #[must_use]
    pub fn history(&self) -> Vec<Message> {
        self.session.history_snapshot()
    }

    /// The session's MCP manager.
    #[must_use]
    pub fn mcp_manager(&self) -> Arc<McpManager> {
        Arc::clone(&self.mcp)
    }

    /// The session's live tool registry.
    #[must_use]
    pub fn tool_registry(&self) -> Arc<sven_tool_registry::ToolRegistry> {
        self.session.tool_registry()
    }

    /// Reloads the registry's MCP tools from the manager, so tools that
    /// appeared after the session started are usable without a rebuild.
    pub async fn refresh_mcp_tools(&self) {
        self.session.refresh_mcp_tools().await;
    }

    /// A handle on the kernel: its event sink, status and observations, for
    /// a surface that watches more than the event stream.
    #[must_use]
    pub fn handle(&self) -> RuntimeHandle {
        self.session.handle()
    }

    /// Lets the kernel finish what it has queued after the controller is
    /// gone, which is what flushes the audit log at the end of a one-shot
    /// run.
    pub fn detach(self) {
        self.session.detach();
    }

    /// Waits for a machine that ends - verified-task - and returns what it
    /// recorded.
    ///
    /// # Errors
    ///
    /// The kernel task panicked or was cancelled.
    pub async fn join(self) -> Result<sven_hsm::ErasedReport, tokio::task::JoinError> {
        self.session.join().await
    }
}

/// The one place a session is assembled: a [`RuntimeBuilder`] set up from
/// `options` and `spec`, started on `history` and, when given, on an
/// existing MCP manager, and wired to whoever answers its gates.
async fn assemble(
    options: &SessionOptions,
    spec: &SessionSpec,
    history: Vec<Message>,
    mcp: Option<Arc<McpManager>>,
) -> anyhow::Result<(KernelAgentSession, mpsc::Receiver<McpEvent>)> {
    // The session recalls earlier outputs from its journal by id (CTX-3).
    let mut runtime = options.runtime.clone();
    runtime.journal = options.journal.as_ref().map(sven_journal::Journal::reader);
    let mut builder = RuntimeBuilder::new(Arc::clone(&options.config), spec.machine.clone())
        .with_runtime_context(runtime)
        .with_model_config(spec.model.clone())
        .with_agent_mode(spec.permissions)
        .with_approval_mode(options.approval)
        .with_allow_interactive_oauth(options.allow_interactive_oauth)
        .with_decoding(options.decoding)
        .with_initial_history(history);
    if let Some(timeout_ms) = options.wait_for_mcp_tools_ms {
        builder = builder.with_wait_for_mcp_tools(timeout_ms);
    }
    if let Gates::Modal(questions) = &options.gates {
        let questions = match &options.journal {
            Some(journal) => crate::journal::journal_questions(journal.clone(), questions.clone()),
            None => questions.clone(),
        };
        builder = builder.with_tool_question_tx(questions);
    }
    if let Some(slot) = &options.abort_slot {
        builder = builder.with_cancel_handle(Arc::clone(slot));
    }
    if let Some(requester) = &options.permission_requester {
        let requester: Arc<dyn PermissionRequester> = match &options.journal {
            Some(journal) => {
                crate::journal::journaled_requester(Arc::clone(requester), journal.clone())
            }
            None => Arc::clone(requester),
        };
        builder = builder.with_permission_requester(requester);
    }
    if let Some(mcp) = mcp {
        builder = builder.with_mcp_manager(mcp);
    }
    if let Some(provider) = options
        .provider_factory
        .as_ref()
        .and_then(|factory| factory(&spec.model, spec.permissions))
    {
        builder = builder.with_model_provider(provider);
    }
    let mut bundle = builder
        .build_session()
        .await
        .context("kernel session init")?;
    let events = match &options.journal {
        Some(journal) => {
            let by = matches!(options.gates, Gates::Unattended).then_some("unattended");
            bundle.channels = crate::journal::journal_gates(journal.clone(), bundle.channels, by);
            crate::journal::tee(
                journal.clone(),
                options.events.clone(),
                diagnostician_for(options, spec, journal),
            )
        }
        None => options.events.clone(),
    };
    Ok(match &options.gates {
        Gates::Unattended => KernelAgentSession::spawn_unattended(bundle, events),
        Gates::Modal(questions) => KernelAgentSession::spawn(bundle, events, questions.clone()),
        Gates::Host(responder) => {
            KernelAgentSession::spawn_answering(bundle, events, Arc::clone(responder))
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use sven_model::ResponseEvent;
    use sven_model_mock::ScriptedMockProvider;

    use super::*;

    fn config() -> Arc<Config> {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        Arc::new(config)
    }

    fn model(name: &str) -> ModelConfig {
        ModelConfig {
            provider: "mock".into(),
            name: name.into(),
            ..ModelConfig::default()
        }
    }

    /// Options whose provider answers every turn with `reply`, and a counter
    /// of how many sessions were built on it.
    fn options(
        reply: &'static str,
    ) -> (SessionOptions, mpsc::Receiver<AgentEvent>, Arc<AtomicUsize>) {
        let (events, rx) = mpsc::channel(256);
        let builds = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&builds);
        let mut options = SessionOptions::new(config(), RuntimeContext::empty(), events);
        options.provider_factory = Some(Box::new(move |_, _| {
            counted.fetch_add(1, Ordering::SeqCst);
            Some(Box::new(ScriptedMockProvider::always_text(reply)))
        }));
        (options, rx, builds)
    }

    /// Everything the session emits until the turn ends.
    async fn turn(rx: &mut mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while let Ok(Some(event)) = tokio::time::timeout_at(deadline, rx.recv()).await {
            let done = matches!(event, AgentEvent::TurnComplete);
            out.push(event);
            if done {
                break;
            }
        }
        out
    }

    #[test]
    fn the_reactive_machine_runs_every_coding_mode() {
        for mode in [AgentMode::Agent, AgentMode::Plan, AgentMode::Research] {
            assert_eq!(machine_for(mode), "agent", "{mode}");
        }
    }

    #[tokio::test]
    async fn the_same_mode_and_model_keep_the_session() {
        let (options, mut rx, builds) = options("hello");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.submit("one".into(), None, None).await.unwrap();
        turn(&mut rx).await;
        session
            .submit("two".into(), Some(AgentMode::Agent), Some(model("a")))
            .await
            .unwrap();
        turn(&mut rx).await;

        assert_eq!(builds.load(Ordering::SeqCst), 1, "no rebuild");
    }

    #[tokio::test]
    async fn a_new_mode_rebuilds_the_session_with_the_conversation_and_the_mcp_manager() {
        let (options, mut rx, builds) = options("hello");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();
        let manager = session.mcp_manager();

        session
            .submit("remember this".into(), None, None)
            .await
            .unwrap();
        turn(&mut rx).await;
        session
            .submit("again".into(), Some(AgentMode::Plan), None)
            .await
            .unwrap();
        turn(&mut rx).await;

        assert_eq!(builds.load(Ordering::SeqCst), 2, "one rebuild");
        assert_eq!(session.spec().permissions, AgentMode::Plan);
        assert!(
            Arc::ptr_eq(&manager, &session.mcp_manager()),
            "same MCP manager"
        );
        let history = session.history();
        assert!(
            history.iter().any(|m| m.as_text() == Some("remember this")),
            "the first turn survives the rebuild: {history:?}"
        );
    }

    #[tokio::test]
    async fn a_new_model_rebuilds_the_session_but_new_limits_alone_do_not() {
        let (options, mut rx, builds) = options("hello");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        let tighter = ModelConfig {
            max_tokens: Some(1000),
            ..model("a")
        };
        session
            .submit("one".into(), None, Some(tighter.clone()))
            .await
            .unwrap();
        turn(&mut rx).await;
        assert_eq!(builds.load(Ordering::SeqCst), 1);
        assert_eq!(
            session.spec().model.max_tokens,
            Some(1000),
            "the limits are kept"
        );

        session
            .submit("two".into(), None, Some(model("b")))
            .await
            .unwrap();
        turn(&mut rx).await;
        assert_eq!(builds.load(Ordering::SeqCst), 2);
        assert_eq!(session.spec().model.name, "b");
    }

    #[tokio::test]
    async fn a_resubmitted_conversation_replaces_the_one_the_session_held() {
        let (options, mut rx, _builds) = options("ok");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();
        session.submit("original".into(), None, None).await.unwrap();
        turn(&mut rx).await;

        session
            .resubmit(
                vec![Message::user("edited"), Message::assistant("answer")],
                "follow up".into(),
                None,
                None,
            )
            .await
            .unwrap();
        turn(&mut rx).await;

        let history = session.history();
        assert!(history.iter().any(|m| m.as_text() == Some("edited")));
        assert!(!history.iter().any(|m| m.as_text() == Some("original")));
    }

    #[tokio::test]
    async fn a_journaled_session_records_each_message_once_through_a_rebuild() {
        let dir = tempfile::tempdir().unwrap();
        let journal =
            sven_journal::Journal::open(dir.path(), "c1", sven_journal::Writer::host("h1"))
                .unwrap();
        let (mut options, mut rx, builds) = options("hello");
        options.journal = Some(journal);
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.submit("one".into(), None, None).await.unwrap();
        turn(&mut rx).await;
        session
            .submit("two".into(), Some(AgentMode::Plan), None)
            .await
            .unwrap();
        turn(&mut rx).await;
        assert_eq!(builds.load(Ordering::SeqCst), 2, "the second turn rebuilt");

        let entries = sven_journal::read(dir.path(), "c1").unwrap();
        let chat: Vec<String> = sven_journal::chat(&entries, sven_journal::MAIN_THREAD)
            .into_iter()
            .map(|item| match item {
                sven_journal::ChatItem::Message {
                    role,
                    content: sven_journal::Content::Inline { text },
                    ..
                } => format!("{role:?}: {text}"),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            chat,
            [
                "User: one",
                "Assistant: hello",
                "User: two",
                "Assistant: hello"
            ]
        );
    }

    /// The chat of `thread` as `role: text` lines.
    fn journal_chat(dir: &std::path::Path, thread: &str) -> Vec<String> {
        let entries = sven_journal::read(dir, "c1").unwrap();
        sven_journal::chat(&entries, thread)
            .into_iter()
            .map(|item| match item {
                sven_journal::ChatItem::Message {
                    role,
                    content: sven_journal::Content::Inline { text },
                    ..
                } => format!("{role:?}: {text}"),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn journaled(
        reply: &'static str,
    ) -> (
        tempfile::TempDir,
        SessionOptions,
        mpsc::Receiver<AgentEvent>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let journal =
            sven_journal::Journal::open(dir.path(), "c1", sven_journal::Writer::host("h1"))
                .unwrap();
        let (mut options, rx, _builds) = options(reply);
        // The same reply to every request, however many turns.
        options.provider_factory = Some(Box::new(move |_, _| {
            Some(Box::new(sven_model_mock::CallbackProvider::new(
                move |_| vec![ResponseEvent::TextDelta(reply.into()), ResponseEvent::Done],
            )))
        }));
        options.journal = Some(journal);
        (dir, options, rx)
    }

    #[tokio::test]
    async fn an_edited_conversation_goes_on_in_a_forked_thread_of_its_journal() {
        let (dir, options, mut rx) = journaled("hello");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();
        session.submit("one".into(), None, None).await.unwrap();
        turn(&mut rx).await;
        session.submit("two".into(), None, None).await.unwrap();
        turn(&mut rx).await;

        // The person edits their second message: the first exchange is kept.
        let history = session.history();
        let first_reply = history
            .iter()
            .position(|m| m.role == sven_model::Role::Assistant)
            .unwrap();
        let kept = history[..=first_reply].to_vec();
        session
            .resubmit(kept, "two, edited".into(), None, None)
            .await
            .unwrap();
        turn(&mut rx).await;

        let entries = sven_journal::read(dir.path(), "c1").unwrap();
        let fork = entries
            .iter()
            .find_map(|e| match &e.body {
                sven_journal::Body::ThreadForked {
                    thread,
                    from_thread,
                    ..
                } => Some((thread.clone(), from_thread.clone())),
                _ => None,
            })
            .expect("a fork");
        assert_eq!(fork.1, sven_journal::MAIN_THREAD);
        assert_eq!(
            journal_chat(dir.path(), sven_journal::MAIN_THREAD),
            [
                "User: one",
                "Assistant: hello",
                "User: two",
                "Assistant: hello"
            ],
            "the conversation before the edit is unchanged"
        );
        assert_eq!(
            journal_chat(dir.path(), &fork.0),
            [
                "User: one",
                "Assistant: hello",
                "User: two, edited",
                "Assistant: hello"
            ]
        );
    }

    #[tokio::test]
    async fn an_image_alone_is_a_message_of_the_journal_kept_by_digest() {
        let (dir, options, mut rx) = journaled("a cat");
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (mut session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();
        let image = "data:image/png;base64,iVBORw0KGgo=".to_string();
        session
            .submit_parts(
                vec![ContentPart::Image {
                    image_url: image.clone(),
                    detail: None,
                }],
                None,
                None,
            )
            .await
            .unwrap();
        turn(&mut rx).await;

        let journal = session.options().journal.clone().unwrap();
        let entries = journal.entries().unwrap();
        let attachments = entries
            .iter()
            .find_map(|e| match &e.body {
                sven_journal::Body::Message {
                    role: sven_journal::Role::User,
                    attachments,
                    ..
                } => Some(attachments.clone()),
                _ => None,
            })
            .expect("the person's message");
        assert!(
            matches!(&attachments[..], [sven_journal::Content::Stored { .. }]),
            "{attachments:?}"
        );
        assert_eq!(journal.content(&attachments[0]).unwrap(), Some(image));
        drop(dir);
    }

    #[tokio::test]
    async fn a_journaled_session_records_each_question_and_its_answer() {
        let (dir, mut options, mut rx) = journaled("unused");
        let (question_tx, mut questions) = mpsc::channel::<QuestionRequest>(4);
        options.gates = Gates::Modal(question_tx);
        options.provider_factory = Some(Box::new(|_, _| {
            Some(Box::new(ScriptedMockProvider::new(asks_then_concludes())))
        }));
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("which?".into()).await.unwrap();
        let asked = tokio::time::timeout(Duration::from_secs(30), questions.recv())
            .await
            .expect("the question arrives")
            .expect("the channel is open");
        asked.answer_tx.send("Axum".into()).unwrap();
        turn(&mut rx).await;

        let entries = sven_journal::read(dir.path(), "c1").unwrap();
        let (questions, answers): (Vec<_>, Vec<_>) = entries
            .iter()
            .filter_map(|e| match &e.body {
                sven_journal::Body::QuestionAsked { questions, .. } => {
                    Some((questions.clone(), None))
                }
                sven_journal::Body::QuestionAnswered { answer, .. } => {
                    Some((Vec::new(), Some(answer.clone())))
                }
                _ => None,
            })
            .partition(|(_, answer)| answer.is_none());
        assert_eq!(questions.len(), 1, "{entries:?}");
        assert_eq!(questions[0].0, ["Which framework?"]);
        assert_eq!(answers.len(), 1, "{entries:?}");
        assert_eq!(answers[0].1, Some(sven_journal::Content::text("Axum")));
    }

    #[tokio::test]
    async fn a_journaled_session_records_each_approval_and_its_answer() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("probe.txt");
        let (journal_dir, mut options, mut rx) = journaled("unused");
        let (question_tx, mut questions) = mpsc::channel::<QuestionRequest>(4);
        options.approval = ApprovalMode::Manual;
        options.gates = Gates::Modal(question_tx);
        options.provider_factory = Some(writes(&target));
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("write it".into()).await.unwrap();
        let asked = tokio::time::timeout(Duration::from_secs(30), questions.recv())
            .await
            .expect("the approval arrives")
            .expect("the channel is open");
        asked.answer_tx.send("yes".into()).unwrap();
        turn(&mut rx).await;

        let entries = sven_journal::read(journal_dir.path(), "c1").unwrap();
        let tool = entries.iter().find_map(|e| match &e.body {
            sven_journal::Body::ApprovalAsked { tool, .. } => Some(tool.clone()),
            _ => None,
        });
        assert_eq!(tool.as_deref(), Some("write_file"), "{entries:?}");
        assert!(
            entries.iter().any(|e| matches!(
                e.body,
                sven_journal::Body::ApprovalAnswered { approved: true, .. }
            )),
            "{entries:?}"
        );
    }

    /// The model asks one question; the host's gates decide who answers it.
    fn asks_then_concludes() -> Vec<Vec<ResponseEvent>> {
        let ask = serde_json::json!({"questions": [{"prompt": "Which framework?", "options": ["Axum", "Actix"]}]});
        vec![
            vec![
                ResponseEvent::ToolCall {
                    index: 0,
                    id: "q1".into(),
                    name: "ask_question".into(),
                    arguments: ask.to_string(),
                },
                ResponseEvent::Done,
            ],
            vec![
                ResponseEvent::TextDelta("carrying on".into()),
                ResponseEvent::Done,
            ],
        ]
    }

    fn question_result(events: &[AgentEvent]) -> String {
        events
            .iter()
            .find_map(|e| match e {
                AgentEvent::ToolCallFinished {
                    tool_name, output, ..
                } if tool_name == "ask_question" => Some(output.clone()),
                _ => None,
            })
            .expect("the question was answered")
    }

    /// A turn in which the model asks to write `path`.
    fn writes(path: &std::path::Path) -> ProviderFactory {
        let args =
            serde_json::json!({"path": path.to_string_lossy(), "text": "written", "append": false})
                .to_string();
        Box::new(move |_, _| {
            Some(Box::new(ScriptedMockProvider::tool_then_text(
                "call-w",
                "write_file",
                args.clone(),
                "done",
            )))
        })
    }

    #[tokio::test]
    async fn under_manual_approval_nobody_approves_a_call_on_a_persons_behalf() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("probe.txt");
        let (mut options, mut rx, _builds) = options("unused");
        options.approval = ApprovalMode::Manual;
        options.gates = Gates::Unattended;
        options.provider_factory = Some(writes(&target));
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("write it".into()).await.unwrap();
        turn(&mut rx).await;

        assert!(!target.exists(), "an unattended session approved a write");
    }

    #[tokio::test]
    async fn under_manual_approval_a_call_runs_once_the_person_at_the_modal_approves_it() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("probe.txt");
        let (mut options, mut rx, _builds) = options("unused");
        let (question_tx, mut questions) = mpsc::channel::<QuestionRequest>(4);
        options.approval = ApprovalMode::Manual;
        options.gates = Gates::Modal(question_tx);
        options.provider_factory = Some(writes(&target));
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("write it".into()).await.unwrap();
        let asked = tokio::time::timeout(Duration::from_secs(30), questions.recv())
            .await
            .expect("the approval arrives")
            .expect("the channel is open");
        assert!(asked.questions[0].prompt.contains("write_file"));
        asked.answer_tx.send("yes".into()).unwrap();
        turn(&mut rx).await;

        assert!(target.exists(), "the approved write ran");
    }

    #[tokio::test]
    async fn a_question_at_a_modal_reaches_the_person_and_their_answer_the_model() {
        let (mut options, mut rx, _builds) = options("unused");
        let (question_tx, mut questions) = mpsc::channel::<QuestionRequest>(4);
        options.gates = Gates::Modal(question_tx);
        options.provider_factory = Some(Box::new(|_, _| {
            Some(Box::new(ScriptedMockProvider::new(asks_then_concludes())))
        }));
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("which?".into()).await.unwrap();
        let asked = tokio::time::timeout(Duration::from_secs(30), questions.recv())
            .await
            .expect("the question arrives")
            .expect("the channel is open");
        assert_eq!(asked.questions[0].prompt, "Which framework?");
        asked.answer_tx.send("Axum".into()).unwrap();
        let events = turn(&mut rx).await;

        assert!(question_result(&events).contains("Axum"), "{events:?}");
    }

    /// The session's decoding goes on every request it sends: the sampling
    /// controls and the ask for the sampled tokens back.
    #[tokio::test]
    async fn the_sessions_decoding_reaches_every_request() {
        let (mut options, mut rx, _builds) = options("unused");
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        options.provider_factory = Some(Box::new(move |_, _| {
            let record = Arc::clone(&record);
            Some(Box::new(sven_model_mock::CallbackProvider::new(
                move |req| {
                    record
                        .lock()
                        .unwrap()
                        .push((req.sampling, req.want_logprobs));
                    vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done]
                },
            )))
        }));
        let sampling = sven_model::SamplingParams {
            temperature: Some(0.7),
            top_p: Some(0.9),
            top_k: Some(20),
            seed: Some(41),
        };
        options.decoding = sven_turn::Decoding {
            sampling,
            want_logprobs: true,
            top_logprobs: None,
            sampler_support: None,
        };
        let spec = SessionSpec::for_mode(AgentMode::Agent, model("a"));
        let (session, _mcp) = SessionController::open(options, spec, vec![])
            .await
            .unwrap();

        session.post("hello".into()).await.unwrap();
        turn(&mut rx).await;

        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty(), "the model was asked");
        assert!(
            seen.iter().all(|&(s, logprobs)| s == sampling && logprobs),
            "{seen:?}"
        );
    }
}
