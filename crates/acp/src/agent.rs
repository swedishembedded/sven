// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! [`SvenAcpAgent`] - implements the ACP `Agent` trait for sven.
//!
//! Each `new_session` call opens a kernel session through the shared
//! [`SessionController`], which maps the kernel's outward observation plane
//! onto the same [`AgentEvent`](sven_machines::AgentEvent) stream every other
//! surface consumes. The session is stored in a [`SessionEntry`] keyed by ACP
//! [`SessionId`]. An editor's session is always an agent session: no modes are
//! offered. `set_session_mode` is served for editors of the previous release
//! (negotiated compatibility for one major): `agent` is a no-op, any other
//! mode is refused. A mode is chosen when the session opens, by a parent
//! starting a sub-agent, under [`SESSION_MODE_META_KEY`].
//! `prompt` posts the user message through the session, drains the mapped
//! `AgentEvent` stream, and bridges each event to an ACP `session/update`
//! notification, returning when the turn completes or is cancelled.
//!
//! The struct is intentionally `!Send` (it uses `RefCell` for interior
//! mutability) and lives inside a `tokio::task::LocalSet` spawned by
//! [`crate::serve_stdio`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use agent_client_protocol::{
    AgentCapabilities, AuthenticateRequest, AuthenticateResponse, CancelNotification, Error,
    ErrorCode, InitializeRequest, InitializeResponse, NewSessionRequest, NewSessionResponse,
    PermissionOption, PermissionOptionKind, PromptCapabilities, PromptRequest, PromptResponse,
    RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
    Result as AcpResult, SelectedPermissionOutcome, SessionNotification, SetSessionModeRequest,
    SetSessionModeResponse, StopReason, ToolCallUpdate, ToolCallUpdateFields,
};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, warn};

/// How long `send_notification` waits for the I/O background task to flush a
/// `session/update` notification before giving up.
///
/// The background task calls `conn.session_notification(...).await`, which
/// writes to stdout.  If the IDE stops reading stdout the write stalls and
/// the ack never arrives.  Rather than blocking the entire `prompt()` future
/// (and therefore the whole LocalSet) indefinitely, we time-out and continue
/// streaming - the IDE will have to cope with the dropped notification.
const NOTIFY_ACK_TIMEOUT: Duration = Duration::from_secs(30);

/// How long to wait, by default, for the IDE to respond to a
/// `session/request_permission` request before defaulting to denial.
pub const DEFAULT_PERMISSION_TIMEOUT: Duration = Duration::from_secs(60);

use sven_bootstrap::memory_stores::MemoryStores;
use sven_bootstrap::session_handles::HumanGate;
use sven_bootstrap::task_tool::{CancelToolParams, CANCEL_TOOL_METHOD, SESSION_MODE_META_KEY};
use sven_bootstrap::{Config, RuntimeContext};
use sven_frontend::{Gates, SessionController, SessionOptions, SessionSpec};
use sven_hsm::ToolCapability;
use sven_machines::AgentEvent;
use sven_turn::trace::{Outcome, TurnTrace};
use sven_vocab::{AgentMode, ApprovalMode, TraceContext};

/// `_meta` key under which a permission request names the capability the call
/// exercises, as the agent's kernel classed it (`"WriteFile"`, ...). A `task`
/// parent answering its sub-agent reads it; a client may ignore it.
pub use sven_bootstrap::task_tool::CAPABILITY_META_KEY;

use crate::bridge::agent_event_to_session_update;
use crate::turn_report::{budget_stop_reason, spent_meta, TurnUsage};

const SVEN_VERSION: &str = env!("CARGO_PKG_VERSION");

// ─── Inter-task messaging ─────────────────────────────────────────────────────

/// Messages sent from the `Agent` trait methods to the background task that
/// owns the [`AgentSideConnection`] so it can call `conn.session_notification`
/// or `conn.request_permission`.
pub enum ConnMessage {
    SessionUpdate(SessionNotification, oneshot::Sender<()>),
    /// Request IDE permission for a tool call.  The background task calls
    /// `conn.request_permission(request)` and sends the result back.
    RequestPermission {
        request: RequestPermissionRequest,
        response_tx: oneshot::Sender<RequestPermissionResponse>,
    },
}

// ─── AcpPermissionRequester ───────────────────────────────────────────────────

/// Implements [`sven_tool_api::PermissionRequester`] by forwarding permission
/// requests to the IDE over ACP via the `session/request_permission` method.
///
/// Created per session in [`SvenAcpAgent::new_session`] and passed to
/// [`SessionOptions::permission_requester`] so that tools with
/// `ApprovalPolicy::Ask` gate their execution on an explicit IDE approval.
struct AcpPermissionRequester {
    session_id: String,
    conn_tx: mpsc::UnboundedSender<ConnMessage>,
    /// How long to wait for the answer before denying the call. Always
    /// bounded: a client that never answers must not stall the session.
    timeout: Duration,
}

#[async_trait::async_trait]
impl sven_tool_api::PermissionRequester for AcpPermissionRequester {
    async fn request_permission(
        &self,
        call: &sven_tool_api::ToolCall,
        capability: ToolCapability,
    ) -> bool {
        self.ask(call, capability).await
    }
}

impl AcpPermissionRequester {
    /// Asks the client about `call`, naming `capability` in the request's
    /// `_meta`; `false` unless the client allows it within the timeout.
    async fn ask(&self, call: &sven_tool_api::ToolCall, capability: ToolCapability) -> bool {
        // Clone all borrowed data up-front so the future is 'static and Send.
        let call_id = call.id.clone();
        let call_name = call.name.clone();
        let call_args = call.args.clone();
        let session_id = self.session_id.clone();
        let conn_tx = self.conn_tx.clone();

        // A unit variant always serializes, to its name.
        let meta = serde_json::to_value(capability).ok().map(|cap| {
            let mut meta = serde_json::Map::new();
            meta.insert(CAPABILITY_META_KEY.to_string(), cap);
            meta
        });
        let tool_call_update = ToolCallUpdate::new(
            call_id,
            ToolCallUpdateFields::new()
                .title(call_name.clone())
                .raw_input(call_args),
        )
        .meta(meta);

        let allow_once_id = "allow_once";
        let reject_once_id = "reject_once";

        let options = vec![
            PermissionOption::new(allow_once_id, "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new(reject_once_id, "Reject", PermissionOptionKind::RejectOnce),
        ];

        let allow_ids: HashSet<String> = options
            .iter()
            .filter(|o| {
                matches!(
                    o.kind,
                    PermissionOptionKind::AllowOnce | PermissionOptionKind::AllowAlways
                )
            })
            .map(|o| o.option_id.0.to_string())
            .collect();

        let request = RequestPermissionRequest::new(session_id, tool_call_update, options);

        let (response_tx, response_rx) = oneshot::channel();
        if conn_tx
            .send(ConnMessage::RequestPermission {
                request,
                response_tx,
            })
            .is_err()
        {
            warn!(
                tool = %call_name,
                "ACP permission request failed: conn_tx closed - denying"
            );
            return false;
        }

        let answered = tokio::time::timeout(self.timeout, response_rx).await;
        match answered {
            Ok(Ok(response)) => match &response.outcome {
                RequestPermissionOutcome::Selected(SelectedPermissionOutcome {
                    option_id, ..
                }) => allow_ids.contains(&option_id.0.to_string()),
                RequestPermissionOutcome::Cancelled | _ => false,
            },
            Ok(Err(_)) => {
                warn!(tool = %call_name, "ACP permission response channel dropped - denying");
                false
            }
            Err(_) => {
                warn!(
                    tool = %call_name,
                    "ACP permission request timed out after {}s - denying",
                    self.timeout.as_secs()
                );
                false
            }
        }
    }
}

// ─── Session entry ────────────────────────────────────────────────────────────

/// Per-session state stored inside [`SvenAcpAgent`].
struct SessionEntry {
    /// The kernel session, bridged onto the shared [`AgentEvent`] stream.
    /// Rebuilt - by the controller, which carries the conversation and the
    /// MCP servers over - when the mode or model changes, never during a
    /// turn.
    session: tokio::sync::Mutex<SessionController>,
    /// The model the agent switched to during a turn (`system`
    /// switch_model): the session is rebuilt on it before the next turn
    /// starts.
    switched_model: std::sync::Mutex<Option<sven_model_drivers::ModelConfig>>,
    /// How many `prompt` calls are running or waiting on this session. A
    /// rebuild happens only while it is zero.
    turns_in_flight: AtomicUsize,
    /// Receiver for this session's mapped [`AgentEvent`] stream, drained one
    /// turn at a time by `prompt`.
    event_rx: tokio::sync::Mutex<mpsc::Receiver<AgentEvent>>,
    /// Cancellation sender; replaced on each new prompt turn.
    cancel_tx: tokio::sync::Mutex<Option<oneshot::Sender<()>>>,
    /// The session's trace: each prompt opens its turn on it (under the
    /// context the client sent in the prompt's `_meta`, if any), and the
    /// session's model requests and sub-agents are stages of that turn.
    trace: TurnTrace,
}

impl SessionEntry {
    /// Counts a `prompt` as in flight until the returned guard drops.
    fn begin_turn(&self) -> TurnInFlight<'_> {
        self.turns_in_flight.fetch_add(1, Ordering::SeqCst);
        TurnInFlight(&self.turns_in_flight)
    }

    /// What `session` runs next: on the model the agent last switched to, if
    /// it has switched.
    fn next_spec(&self, session: &SessionController) -> SessionSpec {
        let model = self
            .switched_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .unwrap_or_else(|| session.spec().model.clone());
        SessionSpec {
            model,
            ..session.spec().clone()
        }
    }
}

/// A `prompt` running on a session; see [`SessionEntry::begin_turn`].
struct TurnInFlight<'a>(&'a AtomicUsize);

impl Drop for TurnInFlight<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

// ─── SvenAcpAgent ─────────────────────────────────────────────────────────────

/// ACP agent implementation backed by the HSM kernel.
///
/// `!Send` due to `RefCell`; must run inside a [`tokio::task::LocalSet`].
pub struct SvenAcpAgent {
    config: Arc<Config>,
    sessions: RefCell<HashMap<String, Arc<SessionEntry>>>,
    conn_tx: mpsc::UnboundedSender<ConnMessage>,
    permission_timeout: Duration,
    approval: ApprovalMode,
    /// The memory stores every session of this server shares.
    memory_stores: MemoryStores,
    /// Where each session's journal is kept, named by its session id; `None`
    /// keeps none.
    journal_root: Option<std::path::PathBuf>,
}

impl SvenAcpAgent {
    pub fn new(config: Arc<Config>, conn_tx: mpsc::UnboundedSender<ConnMessage>) -> Self {
        Self {
            config,
            sessions: RefCell::new(HashMap::new()),
            conn_tx,
            permission_timeout: DEFAULT_PERMISSION_TIMEOUT,
            approval: ApprovalMode::Auto,
            memory_stores: MemoryStores::default(),
            journal_root: None,
        }
    }

    /// Records each session's journal under `root`, named by its session id
    /// (`sven_frontend::journal::open_in`).
    #[must_use]
    pub fn with_journal_root(mut self, root: std::path::PathBuf) -> Self {
        self.journal_root = Some(root);
        self
    }

    /// Runs every session under `approval`. Under [`ApprovalMode::Manual`]
    /// each call that is not read-only is put to the client
    /// (`session/request_permission`) - how a `task` parent under manual
    /// approval sees its sub-agent's calls. Under auto only a tool whose
    /// policy is `Ask` is put to the client: the host's own policy. Every
    /// request carries the call's capability under [`CAPABILITY_META_KEY`].
    #[must_use]
    pub fn with_approval_mode(mut self, approval: ApprovalMode) -> Self {
        self.approval = approval;
        self
    }

    /// Opens the kernel session for `session_id`, working in `cwd`, on the
    /// configured model in `mode`. Every build of it - this one and each
    /// rebuild - sends its events to `event_tx`.
    async fn open_session(
        &self,
        session_id: &str,
        cwd: &std::path::Path,
        mode: AgentMode,
        event_tx: mpsc::Sender<AgentEvent>,
        trace: TurnTrace,
    ) -> AcpResult<SessionController> {
        let requester = Arc::new(AcpPermissionRequester {
            session_id: session_id.to_string(),
            conn_tx: self.conn_tx.clone(),
            timeout: self.permission_timeout,
        });
        let mut runtime = RuntimeContext::auto_detect();
        runtime.project_root = Some(cwd.to_path_buf());
        runtime.memory_stores = self.memory_stores.clone();
        runtime.trace = trace;
        let mut options = SessionOptions::new(Arc::clone(&self.config), runtime, event_tx);
        options.journal = self
            .journal_root
            .as_deref()
            .and_then(|root| sven_frontend::journal::open_in(root, session_id));
        options.approval = self.approval;
        options.gates = Gates::Host(gate_responder(Arc::clone(&requester)));
        // Under manual approval the kernel asks about every call that is not
        // read-only, `Ask` tools included; asking the client again from the
        // registry would put the same call to it twice.
        if self.approval == ApprovalMode::Auto {
            options.permission_requester = Some(requester);
        }
        let spec = SessionSpec::for_mode(mode, self.config.model.clone());
        let (session, _mcp_events) = SessionController::open(options, spec, Vec::new())
            .await
            .map_err(|e| {
                tracing::error!("ACP kernel build error: {e:#}");
                Error::internal_error()
            })?;
        Ok(session)
    }

    /// Replaces `entry`'s session with one running `spec`, carrying the
    /// conversation so far and the MCP servers. `session` is the entry's
    /// locked session; the caller has made sure no turn is running on it.
    /// The model the agent switched to is the session's own from here on.
    async fn rebuild_session(
        &self,
        entry: &SessionEntry,
        session: &mut SessionController,
        spec: SessionSpec,
    ) -> AcpResult<()> {
        session.rebuild(spec).await.map_err(|e| {
            tracing::error!("ACP kernel build error: {e:#}");
            Error::internal_error()
        })?;
        *entry
            .switched_model
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        Ok(())
    }

    /// Records what a turn's `event` changes about the session: a model the
    /// agent switched to, which the session is rebuilt on before the next
    /// turn.
    fn note_turn_event(&self, entry: &SessionEntry, event: &AgentEvent) {
        if let AgentEvent::ModelChanged(model) = event {
            let model = self.config.resolve_model(model);
            *entry
                .switched_model
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(model);
        }
    }
}

/// Answers a session's kernel gates. ACP carries no question from the agent
/// to the client, so nobody can answer one: it is answered at once, saying
/// so. An approval (manual only) goes to the client with the call's
/// capability, bounded by the permission timeout.
fn gate_responder(
    requester: Arc<AcpPermissionRequester>,
) -> sven_bootstrap::session_handles::HumanGateResponder {
    Arc::new(move |gate| match gate {
        HumanGate::Question { reply_tx, .. } => {
            let _ = reply_tx.send(sven_tool_api::NO_USER_ANSWER.to_string());
        }
        HumanGate::Approval {
            capability,
            call,
            reply_tx,
            ..
        } => {
            let requester = Arc::clone(&requester);
            tokio::spawn(async move {
                let approved = match call {
                    Some(call) => {
                        let call = sven_tool_api::ToolCall {
                            id: uuid::Uuid::new_v4().to_string(),
                            name: call.name,
                            args: call.args,
                        };
                        requester.ask(&call, capability).await
                    }
                    None => false,
                };
                let _ = reply_tx.send(approved);
            });
        }
    })
}

impl SvenAcpAgent {
    /// How long a tool call waits for the client's permission answer before
    /// it is denied.
    #[must_use]
    pub fn with_permission_timeout(mut self, timeout: Duration) -> Self {
        self.permission_timeout = timeout;
        self
    }

    /// Clone the session `Arc` out of the `RefCell` without holding a borrow
    /// across an `.await` point.
    /// The turn a prompt starts on `entry`, from its message to its answer.
    async fn run_turn(
        &self,
        args: PromptRequest,
        entry: &Arc<SessionEntry>,
    ) -> AcpResult<PromptResponse> {
        let session_id = args.session_id.to_string();

        // The prompt's text, and its images as the model's own input (a
        // `task` parent hands its sub-agent the pictures it is to look at).
        // Other blocks (audio, embedded resources) are logged and skipped.
        let mut texts = Vec::new();
        let mut images = Vec::new();
        for block in args.prompt {
            match block {
                agent_client_protocol::ContentBlock::Text(t) => texts.push(t.text),
                agent_client_protocol::ContentBlock::Image(image)
                    if image.mime_type.starts_with("image/") =>
                {
                    images.push(sven_model::ContentPart::image(format!(
                        "data:{};base64,{}",
                        image.mime_type, image.data
                    )));
                }
                _ => {
                    debug!(session = %session_id, "ACP prompt: dropping a block that is neither text nor an image")
                }
            }
        }
        let text = texts.join("\n");

        // Counted before the first await, so a mode change that arrives while
        // this turn waits or runs sees it and is refused.
        let _turn = entry.begin_turn();

        // Set up cancellation.
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        *entry.cancel_tx.lock().await = Some(cancel_tx);

        // Take exclusive ownership of this session's event stream for the turn.
        let mut event_rx = entry.event_rx.lock().await;

        // Discard any tail events buffered from a previously cancelled or
        // errored turn (e.g. a stray `Aborted` the kernel emits on cancel) so
        // they never bleed into this prompt. A normal turn consumes its own
        // `TurnComplete`, leaving the stream empty here, so this is a no-op
        // in the common case.
        while event_rx.try_recv().is_ok() {}

        // Post the user message to the kernel, on the model the agent last
        // switched to.
        {
            let mut session = entry.session.lock().await;
            if entry
                .switched_model
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_some()
            {
                let spec = entry.next_spec(&session);
                self.rebuild_session(entry, &mut session, spec).await?;
            }
            // A `/goal` line is the session's goal command, read as the
            // terminal reads it; the turn it starts streams like any other.
            match sven_frontend::goal::goal_line(&text) {
                None if !images.is_empty() => {
                    let mut parts = vec![sven_model::ContentPart::Text { text }];
                    parts.extend(images);
                    if let Err(e) = session.submit_parts(parts, None, None).await {
                        return Err(Error::new(
                            i32::from(ErrorCode::InternalError),
                            e.to_string(),
                        ));
                    }
                }
                None => {
                    let _ = session.post(text).await;
                }
                Some(sven_frontend::goal::GoalLine::Command(command)) => {
                    if let Err(e) = session.goal(command, true).await {
                        return Err(Error::new(
                            i32::from(ErrorCode::InvalidRequest),
                            e.to_string(),
                        ));
                    }
                }
                Some(line) => {
                    let reply = match line {
                        sven_frontend::goal::GoalLine::Usage(usage) => usage,
                        _ => sven_frontend::goal::describe(session.current_goal().as_ref()),
                    };
                    let update = agent_event_to_session_update(&AgentEvent::TextDelta(reply));
                    if let Some(update) = update {
                        self.send_notification(SessionNotification::new(
                            args.session_id.clone(),
                            update,
                        ))
                        .await;
                    }
                    return Ok(PromptResponse::new(StopReason::EndTurn));
                }
            }
        }

        // Bridge AgentEvents to ACP session/update notifications until the turn
        // completes (TurnComplete), is aborted (Aborted), or errors.
        let mut stop_reason = None::<StopReason>;
        let mut agent_error = None::<String>;
        // What the turn used, reported with its response so a client that
        // pays for this agent (a `task` parent) can charge it.
        let mut used = TurnUsage::default();
        // What this turn takes of the process's run budget, reported with
        // the response for a parent to charge.
        let budget = sven_model_drivers::run_budget::installed();
        let budget_before = budget.map(|b| b.spent());

        // Pin the oneshot receiver so it can be polled repeatedly in select!
        // without being moved on the first iteration.
        tokio::pin!(cancel_rx);

        loop {
            tokio::select! {
                _ = &mut cancel_rx => {
                    // Cancellation requested from `cancel()`.
                    entry.session.lock().await.cancel().await;
                    stop_reason = Some(StopReason::Cancelled);
                    break;
                }
                maybe_ev = event_rx.recv() => {
                    let ev = match maybe_ev {
                        Some(ev) => ev,
                        None => break,
                    };

                    match ev {
                        AgentEvent::Error(msg) => {
                            agent_error = Some(msg);
                            break;
                        }
                        AgentEvent::TurnComplete => {
                            stop_reason = Some(StopReason::EndTurn);
                            break;
                        }
                        AgentEvent::Aborted { .. } => {
                            // A user-initiated abort (Esc, Ctrl+C, /abort, or
                            // the thinking watchdog) is terminal on its own -
                            // the kernel no longer follows it with a
                            // `TurnComplete`, so this must break the loop
                            // itself or a cancelled turn would hang forever
                            // waiting for an event that will never arrive.
                            stop_reason = Some(StopReason::Cancelled);
                            break;
                        }
                        other => {
                            used.add(&other);
                            self.note_turn_event(entry, &other);
                            // Non-terminal events are forwarded when they
                            // have an ACP equivalent; the loop keeps draining
                            // until a terminal `TurnComplete`/`Aborted`/
                            // `Error` arrives.
                            if let Some(update) = agent_event_to_session_update(&other) {
                                let notification =
                                    SessionNotification::new(args.session_id.clone(), update);
                                self.send_notification(notification).await;
                            }
                        }
                    }
                }
            }
        }

        if let Some(msg) = agent_error {
            // A turn the run budget ended is a stop, not a failure: the
            // client learns which bound from the stop reason.
            match budget.and_then(|b| b.exhausted()) {
                Some(exhausted) => stop_reason = Some(budget_stop_reason(exhausted.bound)),
                None => {
                    warn!(session = %session_id, error_bytes = msg.len(), "ACP prompt: kernel reported error");
                    return Err(Error::new(i32::from(ErrorCode::InternalError), msg));
                }
            }
        }

        let response =
            PromptResponse::new(stop_reason.unwrap_or(StopReason::EndTurn)).usage(used.into_acp());
        Ok(match budget.zip(budget_before) {
            Some((budget, before)) => response.meta(spent_meta(budget.spent().since(before))),
            None => response,
        })
    }

    /// Test seam: the stage records of `session_id`'s trace.
    #[cfg(test)]
    pub(crate) fn stage_records(&self, session_id: &str) -> Vec<sven_turn::trace::StageRecord> {
        self.get_session(session_id)
            .map(|entry| entry.trace.records())
            .unwrap_or_default()
    }

    fn get_session(&self, session_id: &str) -> Option<Arc<SessionEntry>> {
        self.sessions.borrow().get(session_id).cloned()
    }

    /// Send one `session/update` notification to the client via the background
    /// task.  Waits for the notification to be dispatched, but gives up after
    /// [`NOTIFY_ACK_TIMEOUT`] to avoid stalling `prompt()` when the IDE stops
    /// draining stdout.
    async fn send_notification(&self, notification: SessionNotification) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .conn_tx
            .send(ConnMessage::SessionUpdate(notification, ack_tx))
            .is_ok()
        {
            let _ = tokio::time::timeout(NOTIFY_ACK_TIMEOUT, ack_rx).await;
        }
    }
}

// ─── ACP Agent trait implementation ──────────────────────────────────────────

/// The mode a parent asked its sub-agent's session to be built in, `Agent`
/// when it named none. A name that is not a mode is refused: building the
/// session in another mode would hold the child to a different policy than
/// its parent decided.
fn requested_mode(meta: Option<&agent_client_protocol::Meta>) -> AcpResult<AgentMode> {
    let Some(name) = meta.and_then(|m| m.get(SESSION_MODE_META_KEY)) else {
        return Ok(AgentMode::Agent);
    };
    name.as_str()
        .and_then(|name| AgentMode::parse(name).ok())
        .ok_or_else(|| {
            Error::invalid_params().data(format!("{SESSION_MODE_META_KEY} is not a mode: {name}"))
        })
}

#[async_trait::async_trait(?Send)]
impl agent_client_protocol::Agent for SvenAcpAgent {
    async fn initialize(&self, args: InitializeRequest) -> AcpResult<InitializeResponse> {
        debug!(
            "ACP initialize: protocol_version={:?}",
            args.protocol_version
        );
        let caps = AgentCapabilities::new()
            .prompt_capabilities(PromptCapabilities::new().embedded_context(true).image(true));
        Ok(InitializeResponse::new(args.protocol_version)
            .agent_capabilities(caps)
            .agent_info(
                agent_client_protocol::Implementation::new("sven", SVEN_VERSION)
                    .title("Sven AI Coding Agent".to_string()),
            ))
    }

    async fn authenticate(&self, _args: AuthenticateRequest) -> AcpResult<AuthenticateResponse> {
        Ok(AuthenticateResponse::new())
    }

    async fn new_session(&self, args: NewSessionRequest) -> AcpResult<NewSessionResponse> {
        debug!("ACP new_session: cwd={:?}", args.cwd);

        let session_id = uuid::Uuid::new_v4().to_string();
        let mode = requested_mode(args.meta.as_ref())?;

        // The event receiver is drained one turn at a time by `prompt`; every
        // build of the session (a model switch rebuilds it) sends into it.
        let (event_tx, event_rx) = mpsc::channel::<AgentEvent>(256);
        let trace = TurnTrace::default();
        let session = self
            .open_session(&session_id, &args.cwd, mode, event_tx, trace.clone())
            .await?;

        let entry = Arc::new(SessionEntry {
            session: tokio::sync::Mutex::new(session),
            switched_model: std::sync::Mutex::new(None),
            turns_in_flight: AtomicUsize::new(0),
            event_rx: tokio::sync::Mutex::new(event_rx),
            cancel_tx: tokio::sync::Mutex::new(None),
            trace,
        });

        self.sessions.borrow_mut().insert(session_id.clone(), entry);

        let mut response = NewSessionResponse::new(session_id);
        if args
            .meta
            .as_ref()
            .is_some_and(|m| m.contains_key(SESSION_MODE_META_KEY))
        {
            response.meta = Some(
                [(SESSION_MODE_META_KEY.to_string(), mode.to_string().into())]
                    .into_iter()
                    .collect(),
            );
        }
        Ok(response)
    }

    /// A prompt is a turn of the session's trace: a child span of the context
    /// the client sent in the prompt's `_meta` (`traceparent`, `tracestate`),
    /// or a new trace when it sent none or one that is not valid.
    async fn prompt(&self, args: PromptRequest) -> AcpResult<PromptResponse> {
        let session_id = args.session_id.to_string();
        debug!("ACP prompt: session={session_id}");

        let entry = self
            .get_session(&session_id)
            .ok_or_else(Error::invalid_params)?;
        let caller = args.meta.as_ref().and_then(TraceContext::from_meta);
        let turn = entry.trace.open_turn(caller.as_ref());
        let result = self.run_turn(args, &entry).await;
        turn.finish(match &result {
            Ok(response) if response.stop_reason == StopReason::Cancelled => Outcome::Cancelled,
            Ok(_) => Outcome::Ok,
            Err(_) => Outcome::Error,
        });
        result
    }

    /// `session/set_mode`, served for editors of the previous release, which
    /// call it when the person picks a mode. Every session is an agent
    /// session, so `agent` succeeds and changes nothing. `plan` and
    /// `research` restrict tools and cannot be applied to an open session;
    /// accepting them would let the editor believe tools are restricted when
    /// they are not, so they are refused (fail closed), as is any other word.
    async fn set_session_mode(
        &self,
        args: SetSessionModeRequest,
    ) -> AcpResult<SetSessionModeResponse> {
        let session_id = args.session_id.to_string();
        debug!(
            "ACP set_session_mode: session={session_id} mode={}",
            args.mode_id
        );
        self.get_session(&session_id)
            .ok_or_else(Error::invalid_params)?;
        match AgentMode::parse(&args.mode_id.to_string()) {
            Ok(AgentMode::Agent) => Ok(SetSessionModeResponse::new()),
            Ok(mode) => Err(Error::invalid_params().data(format!(
                "a session cannot change its mode to {mode}: a mode is chosen when the session opens, with `_meta[\"{SESSION_MODE_META_KEY}\"]` on session/new"
            ))),
            Err(unknown) => Err(Error::invalid_params().data(unknown.to_string())),
        }
    }

    async fn cancel(&self, args: CancelNotification) -> AcpResult<()> {
        let session_id = args.session_id.to_string();
        debug!("ACP cancel: session={session_id}");

        if let Some(entry) = self.get_session(&session_id) {
            let mut guard = entry.cancel_tx.lock().await;
            if let Some(tx) = guard.take() {
                let _ = tx.send(());
            }
        }
        Ok(())
    }

    /// The one extension a parent sends: stop one call of a session by the
    /// id it was reported under ([`CANCEL_TOOL_METHOD`]). Anything else, or
    /// a call no longer running, changes nothing.
    async fn ext_notification(
        &self,
        args: agent_client_protocol::ExtNotification,
    ) -> AcpResult<()> {
        if &*args.method != CANCEL_TOOL_METHOD {
            debug!(method = %args.method, "ACP: ignoring an unknown extension notification");
            return Ok(());
        }
        let Ok(params) = serde_json::from_str::<CancelToolParams>(args.params.get()) else {
            warn!("ACP {CANCEL_TOOL_METHOD}: malformed params");
            return Ok(());
        };
        if let Some(entry) = self.get_session(&params.session_id) {
            let stopped = entry.session.lock().await.cancel_tool(&params.tool_call_id);
            debug!(session = %params.session_id, call = %params.tool_call_id, stopped, "ACP {CANCEL_TOOL_METHOD}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(input: u32, output: u32) -> AgentEvent {
        AgentEvent::TokenUsage {
            input,
            output,
            cache_read: 0,
            cache_write: 0,
            cache_read_total: 0,
            cache_write_total: 0,
            max_tokens: 0,
            max_output_tokens: 0,
            cost_usd: None,
            breakdown: None,
        }
    }

    #[test]
    fn a_turn_reports_the_tokens_it_used() {
        let mut used = TurnUsage::default();
        used.add(&usage(100, 20));
        used.add(&AgentEvent::TurnComplete);
        used.add(&usage(50, 5));
        let acp = used.into_acp();
        assert_eq!(
            (acp.input_tokens, acp.output_tokens, acp.total_tokens),
            (150, 25, 175)
        );
    }

    async fn ask(timeout: Duration) -> Option<bool> {
        use sven_tool_api::PermissionRequester as _;
        let (conn_tx, mut conn_rx) = mpsc::unbounded_channel();
        let requester = AcpPermissionRequester {
            session_id: "s".into(),
            conn_tx,
            timeout,
        };
        let call = sven_tool_api::ToolCall {
            id: "c".into(),
            name: "shell".into(),
            args: serde_json::json!({"command": "ls"}),
        };
        let asking = requester.request_permission(&call, ToolCapability::ExecuteShell);
        tokio::pin!(asking);
        // Nobody answers; the pending request is held open meanwhile.
        let held = tokio::select! {
            msg = conn_rx.recv() => msg,
            _ = &mut asking => panic!("answered before the request was sent"),
        };
        let Some(ConnMessage::RequestPermission { request, .. }) = &held else {
            panic!("the client is asked");
        };
        let meta = request
            .tool_call
            .meta
            .as_ref()
            .expect("the capability is named");
        assert_eq!(meta[CAPABILITY_META_KEY], "ExecuteShell");
        tokio::time::timeout(Duration::from_secs(15), asking)
            .await
            .ok()
    }

    fn mock_agent() -> SvenAcpAgent {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        let (conn_tx, _conn_rx) = mpsc::unbounded_channel();
        SvenAcpAgent::new(Arc::new(config), conn_tx)
    }

    /// Editors are offered no modes: a session is an agent session, so no
    /// client shows a picker.
    #[tokio::test]
    async fn a_session_offers_no_modes() {
        use agent_client_protocol::Agent as _;
        let agent = mock_agent();
        let dir = tempfile::tempdir().unwrap();
        let started = agent
            .new_session(NewSessionRequest::new(dir.path()))
            .await
            .expect("a session");
        assert!(started.modes.is_none(), "{:?}", started.modes);
    }

    /// N-1: an editor of v8 (sven-vscode 1.4.0) calls `session/set_mode` when
    /// the person picks a mode. Every session already is an agent session, so
    /// `agent` succeeds and changes nothing.
    #[tokio::test]
    async fn setting_the_agent_mode_succeeds_for_an_editor_of_the_previous_release() {
        use agent_client_protocol::Agent as _;
        let agent = mock_agent();
        let dir = tempfile::tempdir().unwrap();
        let started = agent
            .new_session(NewSessionRequest::new(dir.path()))
            .await
            .expect("a session");
        agent
            .set_session_mode(agent_client_protocol::SetSessionModeRequest::new(
                started.session_id.clone(),
                "agent",
            ))
            .await
            .expect("agent is what every session already is");
        let entry = agent
            .get_session(&started.session_id.to_string())
            .expect("the session");
        let session = entry.session.lock().await;
        assert!(session.tool_registry().get("write_file").is_some());
    }

    /// Fail closed: `plan` and `research` restrict tools, and a session
    /// cannot change its mode after it opens. Accepting either would let the
    /// editor believe tools are restricted when they are not, so both are
    /// refused with the way to get the mode. A word that is no mode is refused
    /// naming the modes; so is a session that does not exist.
    #[tokio::test]
    async fn setting_a_restricting_or_unknown_mode_is_refused() {
        use agent_client_protocol::Agent as _;
        let agent = mock_agent();
        let dir = tempfile::tempdir().unwrap();
        let started = agent
            .new_session(NewSessionRequest::new(dir.path()))
            .await
            .expect("a session");
        let set = |session: &str, mode: &str| {
            agent.set_session_mode(agent_client_protocol::SetSessionModeRequest::new(
                session.to_string(),
                mode.to_string(),
            ))
        };
        let id = started.session_id.to_string();

        for mode in ["plan", "research"] {
            let refused = set(&id, mode).await.expect_err("a restricting mode");
            assert_eq!(refused.code, ErrorCode::InvalidParams, "{mode}");
            let message = refused.data.expect("a reason").to_string();
            assert!(message.contains(SESSION_MODE_META_KEY), "{message}");
            assert!(message.contains("opens"), "{message}");
        }

        let unknown = set(&id, "chat").await.expect_err("not a mode");
        assert_eq!(unknown.code, ErrorCode::InvalidParams);
        let message = unknown.data.expect("a reason").to_string();
        assert!(message.contains("research, plan, agent"), "{message}");

        let missing = set("no-such-session", "agent")
            .await
            .expect_err("no session");
        assert_eq!(missing.code, ErrorCode::InvalidParams);
    }

    /// N-1: an editor of the previous release sends `_meta` keys of its own on
    /// `session/new`; they are ignored, the session is an agent session, and
    /// no mode is echoed for a mode nobody asked for.
    #[tokio::test]
    async fn an_editor_that_sends_meta_keys_sven_does_not_know_still_gets_an_agent_session() {
        use agent_client_protocol::Agent as _;
        let agent = mock_agent();
        let dir = tempfile::tempdir().unwrap();
        let meta: agent_client_protocol::Meta = [("editor.example/trace".to_string(), 1.into())]
            .into_iter()
            .collect();
        let started = agent
            .new_session(NewSessionRequest::new(dir.path()).meta(meta))
            .await
            .expect("a session");
        assert!(started.meta.is_none(), "{:?}", started.meta);
        let entry = agent
            .get_session(&started.session_id.to_string())
            .expect("the session");
        let session = entry.session.lock().await;
        assert!(session.tool_registry().get("write_file").is_some());
    }

    /// A parent starting a sub-agent names its mode when it opens the
    /// session: the session is built in that mode (a research child cannot
    /// write), the mode is echoed so the parent can tell the child took it,
    /// and a name that is not a mode is refused rather than ignored.
    #[tokio::test]
    async fn a_parent_names_its_sub_agents_mode_when_it_opens_the_session() {
        use agent_client_protocol::Agent as _;
        let agent = mock_agent();
        let dir = tempfile::tempdir().unwrap();
        let open = |mode: &str| {
            let meta: agent_client_protocol::Meta =
                [(SESSION_MODE_META_KEY.to_string(), mode.into())]
                    .into_iter()
                    .collect();
            agent.new_session(NewSessionRequest::new(dir.path()).meta(meta))
        };

        let started = open("research").await.expect("a research session");
        let echoed = started
            .meta
            .as_ref()
            .and_then(|m| m.get(SESSION_MODE_META_KEY));
        assert_eq!(echoed, Some(&serde_json::json!("research")));
        let entry = agent
            .get_session(&started.session_id.to_string())
            .expect("the session");
        let session = entry.session.lock().await;
        assert!(session.tool_registry().get("write_file").is_none());
        assert!(session.tool_registry().get("read_file").is_some());
        drop(session);

        let refused = open("chat").await.expect_err("not a mode");
        assert_eq!(refused.code, ErrorCode::InvalidParams);
    }

    /// Under manual approval a kernel approval goes to the client as a
    /// permission request naming the call's capability; a question gets the
    /// no-user answer.
    #[tokio::test]
    async fn a_kernel_approval_goes_to_the_client_with_its_capability() {
        let (conn_tx, mut conn_rx) = mpsc::unbounded_channel();
        let respond = gate_responder(Arc::new(AcpPermissionRequester {
            session_id: "s".into(),
            conn_tx,
            timeout: Duration::from_secs(5),
        }));
        let (reply_tx, reply_rx) = oneshot::channel();
        respond(HumanGate::Approval {
            capability: ToolCapability::NetworkAccess,
            prompt: "fetch".into(),
            call: Some(sven_hsm::GatedCall {
                name: "web_fetch".into(),
                args: serde_json::json!({"url": "https://example.com"}),
            }),
            reply_tx,
        });
        let Some(ConnMessage::RequestPermission {
            request,
            response_tx,
        }) = conn_rx.recv().await
        else {
            panic!("the client is asked");
        };
        let meta = request.tool_call.meta.expect("the capability is named");
        assert_eq!(meta[CAPABILITY_META_KEY], "NetworkAccess");
        let allow = request.options[0].option_id.clone();
        let _ = response_tx.send(RequestPermissionResponse::new(
            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(allow)),
        ));
        assert!(reply_rx.await.unwrap(), "the client allowed it");

        let (reply_tx, reply_rx) = oneshot::channel();
        respond(HumanGate::Question {
            prompt: "which?".into(),
            reply_tx,
        });
        assert_eq!(reply_rx.await.unwrap(), sven_tool_api::NO_USER_ANSWER);
    }

    /// A client that never answers a permission request cannot stall the
    /// session: the call is denied once the wait runs out. The request names
    /// the call's capability, as every request from a tool's policy does.
    #[tokio::test]
    async fn an_unanswered_permission_request_is_denied_when_its_wait_runs_out() {
        assert_eq!(ask(Duration::from_millis(20)).await, Some(false));
    }

    /// A parent stops one call of its child by the id the child reported it
    /// under: that call is answered as cancelled and the turn goes on to its
    /// next reply.
    #[tokio::test]
    async fn one_call_is_stopped_by_its_id_and_the_turn_goes_on() {
        use agent_client_protocol::Agent as _;
        use agent_client_protocol::{SessionUpdate, ToolCallStatus};
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("responses.yaml");
        std::fs::write(
            &script,
            r#"
responses:
  - match_type: contains
    pattern: "wait for it"
    tool_calls:
      - id: hangs
        tool: shell
        args:
          shell_command: "sleep 600"
    after_tool_reply: "went on without it"
"#,
        )
        .unwrap();
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        config.model.mock_responses_file = Some(script.to_string_lossy().into_owned());
        let (conn_tx, mut conn_rx) = mpsc::unbounded_channel();
        let agent = SvenAcpAgent::new(Arc::new(config), conn_tx);
        let id = agent
            .new_session(NewSessionRequest::new(dir.path()))
            .await
            .expect("a session")
            .session_id;
        let turn = agent.prompt(PromptRequest::new(id.clone(), vec!["wait for it".into()]));
        tokio::pin!(turn);
        let mut stopped = None;
        let mut said = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let ended = loop {
            tokio::select! {
                ended = &mut turn => break ended,
                Some(message) = conn_rx.recv() => match message {
                    ConnMessage::SessionUpdate(notification, ack) => {
                        let _ = ack.send(());
                        match notification.update {
                            SessionUpdate::ToolCall(call) if call.tool_call_id.0.as_ref() == "hangs" => {
                                if call.status != ToolCallStatus::InProgress {
                                    stopped = Some(call.status);
                                }
                            }
                            SessionUpdate::AgentMessageChunk(chunk) => {
                                if let agent_client_protocol::ContentBlock::Text(text) = chunk.content {
                                    said.push_str(&text.text);
                                }
                            }
                            _ => {}
                        }
                    }
                    ConnMessage::RequestPermission { request, response_tx } => {
                        let allow = request.options[0].option_id.clone();
                        let _ = response_tx.send(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(allow)),
                        ));
                        // Allowed, it runs: the parent stops it.
                        let params = serde_json::value::to_raw_value(&sven_bootstrap::task_tool::CancelToolParams {
                            session_id: id.to_string(),
                            tool_call_id: "hangs".into(),
                        })
                        .unwrap();
                        agent
                            .ext_notification(agent_client_protocol::ExtNotification::new(
                                sven_bootstrap::task_tool::CANCEL_TOOL_METHOD,
                                params.into(),
                            ))
                            .await
                            .expect("taken");
                    }
                },
                () = tokio::time::sleep_until(deadline) => panic!("the turn did not end: {said:?}"),
            }
        };
        assert_eq!(
            ended.expect("the turn ends").stop_reason,
            StopReason::EndTurn
        );
        assert_eq!(
            stopped,
            Some(ToolCallStatus::Failed),
            "the call was answered as stopped"
        );
        assert!(said.contains("went on without it"), "{said:?}");
    }
}
