// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Transport-agnostic operator **control protocol** and its kernel mappings.
//!
//! This crate owns the wire vocabulary spoken between a remote operator and a
//! running Sven agent:
//!
//! * [`ControlCommand`] - operator → agent (submit input, approve/deny a tool,
//!   list sessions/tools, …).
//! * [`ControlEvent`] - agent → operator (streamed output, tool activity,
//!   session-state changes, …).
//!
//! plus the two **pure** mappings that connect the protocol to the HSM kernel,
//! extracted so every surface shares one definition:
//!
//! * [`ui_event_to_control`] - a kernel [`UiEvent`](sven_hsm::UiEvent) from the
//!   observation bus → the [`ControlEvent`] broadcast to operators.
//! * [`control_command_to_kernel_event`] - an inbound [`ControlCommand`] →
//!   the [`Event`](sven_hsm::Event) posted onto the kernel queue.
//!
//! The crate depends only on `sven-hsm` + `sven-vocab` (plus serde / uuid) -
//! **not** on `sven-tool-registry` or any transport stack.
//! That is what lets `sven-frontend` reuse the protocol and mappings without
//! bloating the interactive binaries.

pub mod activity;
mod capabilities;
pub mod catalog;
mod workspace_read;
pub use workspace_read::{WorkspaceAnswer, WorkspaceEntry, WorkspaceRead, MAX_UNTRACKED_LISTED};
pub mod export;
pub mod limits;
pub mod loops;
pub mod presence;
pub mod remote;
mod reply_language;
pub use reply_language::{reply_language_instruction, REPLY_LANGUAGE_CAPABILITY};

pub use capabilities::{
    host_capabilities, HostOffers, HOST_CAPABILITIES, HOST_CAPABILITIES_HEADER, JOURNAL_CAPABILITY,
    PREVIEW_CAPABILITY, STREAM_IDENTITY_CAPABILITY, TERMINAL_CAPABILITY, USAGE_CAPABILITY,
};

use serde::{Deserialize, Serialize};
use sven_vocab::{AgentMode, ArtifactRef};
use uuid::Uuid;

// ── Operator → Agent commands ─────────────────────────────────────────────────

/// A connected app the person named in a message (`send_input`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MentionedConnector {
    /// The app's name, as the person knows it.
    pub name: String,
    /// Which of the person's accounts of it, when it has several.
    pub account: String,
    /// The start of the names of its tools as the server offers them
    /// (`<app>_<account>__`); its skills' directories start the same way.
    pub tool_prefix: String,
}

/// Commands sent by a remote operator to control the agent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlCommand {
    /// Create (or resume) an agent session.
    ///
    /// Idempotent: for a session the host already runs it changes nothing, so
    /// a controller that cannot know whether the host restarted sends it
    /// before every input. A host that does not run the session yet opens it
    /// with `history` as the conversation so far.
    ///
    /// With `replace_history` the host replaces the conversation of a session
    /// it already runs with `history` (a running turn is cancelled first), so
    /// a controller can take back its last turns - regenerate an answer, edit
    /// a message - without the host keeping what was taken back. The goal the
    /// host kept for the session is dropped with them.
    NewSession {
        /// Caller-supplied session UUID. The node echoes it back in events.
        id: Uuid,
        /// Working directory for the agent (absolute path or relative to the
        /// server's CWD). `None` keeps the server's current directory.
        working_dir: Option<String>,
        /// The conversation so far, oldest first; empty for a new one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        history: Vec<HistoryEntry>,
        /// Replace the conversation of a session the host already runs with
        /// `history`. A host that does not run the session opens it with
        /// `history` either way. Servers that never send the field keep the
        /// idempotent behaviour above.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        replace_history: bool,
        /// The language of the session's replies, as a BCP 47 tag (`sv`):
        /// the host adds one fixed instruction to the session's system
        /// prompt, for the whole conversation. Sent with every `new_session`
        /// of the conversation (the first one a host takes for it sets the
        /// language; later ones change nothing), so a restarted, resumed or
        /// moved conversation keeps it. An unknown, malformed or English tag,
        /// and an absent one, add nothing. Only to a host that announces
        /// [`REPLY_LANGUAGE_CAPABILITY`]; an older host ignores the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_language: Option<String>,
    },

    /// Submit a text message to an active session.
    SendInput {
        session_id: Uuid,
        text: String,
        /// The answer the server shows for this input: the host tags every
        /// event of it with this id ([`ControlEvent::Session::answer_id`]),
        /// so an event of an answer the server already ended (stopped) never
        /// lands in the next one. Absent from an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
        /// Files the person attached to this input, held by the server and
        /// fetched from it by their `uri` (MCP's `files/authorizeDownload`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<ArtifactRef>,
        /// Sent while the session's turn runs, to steer it: the turn takes
        /// it at its next safe point (after the tool calls in flight, before
        /// the model's next step) and from there answers it as this input's
        /// answer, after ending the one it was writing
        /// ([`SessionEvent::Steered`](sven_vocab::SessionEvent::Steered)). One
        /// the turn did not take before it ended is answered next, as a
        /// message. Unset, an input sent while a turn runs is refused. An
        /// older host ignores the field and refuses it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steer: bool,
        /// Someone other than the conversation's owner started this turn (a
        /// person it is shared with): every tool call of the turn, its
        /// sub-agents' included, is put to the server for approval, whatever
        /// the tool's own policy, and nothing of another turn is joined to
        /// it. A host that honours it says so when it attaches
        /// ([`HOST_CAPABILITIES_HEADER`]); the server sends such a turn to no
        /// other host.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        ask_every_tool: bool,
        /// The name of the person who wrote this input when it is not the
        /// conversation's owner (someone it is shared with): a surface shows
        /// the message as theirs (SL-SPEC-004 TUI-28). Absent for the owner,
        /// and from an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        /// The model the person prefers for reading scanned pages
        /// (`document_convert` without a model named), as their service
        /// holds it: it holds from this turn on. Absent leaves the session's
        /// choice as it was; blank clears it. An older host ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ocr_model: Option<String>,
        /// The connected apps the person named in this message: the host
        /// offers their tools in full from this turn on, without a search,
        /// and tells the agent, for this turn only, which were named and
        /// what skills they serve. Only ever adds; an older host ignores it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mentioned_connectors: Vec<MentionedConnector>,
        /// The W3C trace context of the request this input belongs to
        /// (`traceparent`): the host's turn for it is a child span of that
        /// trace, and its uploaded events carry the turn's context
        /// ([`remote::EventEnvelope::traceparent`]). Malformed, all-zero or
        /// absent: the host starts a trace of its own. Only ever adds; an
        /// older host ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        traceparent: Option<String>,
        /// The `tracestate` that goes with `traceparent`, opaque, at most 512
        /// bytes (longer is dropped).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tracestate: Option<String>,
        /// The command the person selected for this input, typed: the host
        /// admits it and runs it with `text` (SL-SPEC-011 INV-1). Only to a
        /// host that announces [`catalog::INVOKE_CAPABILITY`]; an older host
        /// ignores the field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invoke: Option<catalog::Invocation>,
    },

    /// Tell a session something the system hosting it says: a job finished,
    /// a file arrived. Not the person speaking, so the host files it as a
    /// notice (a `User`-role message that names its sender, shown as
    /// [`SessionEvent::Notice`](sven_vocab::SessionEvent::Notice)) and never as
    /// a `SendInput`.
    ///
    /// The session answers it only when `start_turn` is set, and then the
    /// turn ends like any other (`TurnComplete`). A notice for a session whose
    /// turn runs is held until that turn ends. Idempotence is the sender's: a
    /// notice sent twice is told twice.
    Notify {
        session_id: Uuid,
        /// What the host says; `kind` is the sender's own vocabulary.
        event: sven_vocab::Notice,
        /// The host wants the agent to answer now. Absent: it does not.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        start_turn: bool,
        /// The answer the server began for the turn `start_turn` asks for:
        /// the host tags the turn's events and tool approvals with it, as
        /// for a `SendInput`, so the server judges them as that answer's (a
        /// conversation that approves its owner's tool runs approves them).
        /// Absent from an older server: the turn names no answer.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
        /// `peer`: another agent session of the same person sent it, which
        /// the host files as a peer's message (sent only to a host that says
        /// `peer-notice`). Absent: the system's own.
        #[serde(default, skip_serializing_if = "is_system")]
        origin: sven_vocab::NoticeFrom,
    },

    /// Switch the model of an active session.
    ///
    /// `model` is the raw override string an operator types into `/model`
    /// (e.g. `"openrouter/free"`, `"anthropic/claude-opus-4-6"`, or a bare
    /// provider id). The agent-side service resolves it against ITS OWN
    /// configuration (provider configs + API keys) with
    /// `resolve_model_from_config` (`sven-model-drivers`) and rebuilds the session's
    /// kernel around the new provider while PRESERVING conversation history -
    /// so a remote operator's `/model` actually re-points the server-side
    /// session, not just the local UI. Handled by a service layer (it rebuilds
    /// the kernel), not the kernel queue, so it yields no kernel event.
    SetModel { session_id: Uuid, model: String },

    /// Cancel a running session gracefully.
    CancelSession {
        session_id: Uuid,
        /// The answer the person stopped (the server's `answer_id` of its
        /// input). A host stops only that one: the turn running it, or the
        /// message waiting to be answered as it; for any other (one that
        /// already ended) it does nothing, so a late or repeated stop never
        /// reaches the next turn. Absent from servers that predate it, when
        /// the turn running is stopped.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
    },

    /// Cancel one tool call of the session's running turn, by the model's
    /// id for it: it is answered as cancelled and the turn goes on. Nothing
    /// happens when no such call is running (it ended). Handled by the host,
    /// not the kernel queue, so it yields no kernel event.
    CancelTool { session_id: Uuid, call_id: String },

    /// Approve a tool call that is waiting for operator confirmation.
    ApproveTool { session_id: Uuid, call_id: String },

    /// Deny a tool call that is waiting for operator confirmation.
    DenyTool {
        session_id: Uuid,
        call_id: String,
        reason: Option<String>,
    },

    /// Subscribe to live events for a session.
    ///
    /// The node will push `ControlEvent`s on the established stream until
    /// the operator unsubscribes or the connection closes.
    Subscribe { session_id: Uuid },

    /// Stop receiving events for a session.
    Unsubscribe { session_id: Uuid },

    /// Attach to an existing session and request its conversation history.
    ///
    /// The node replies with a single [`ControlEvent::History`] snapshot of the
    /// conversation so far (so a freshly-connected client - a phone that just
    /// scanned the pairing QR, a second CLI joining a shared "tmux-style"
    /// session - sees the existing transcript), and thereafter the client
    /// receives live events on its subscription. This is the "history on
    /// connect" half of multi-client attach; the live half is the ordinary
    /// broadcast subscription.
    Attach { session_id: Uuid },

    /// Request the current list of sessions.
    ListSessions,

    /// Request the schemas of all tools registered on the node.
    ///
    /// The node responds with a [`ControlEvent::ToolList`] broadcast.
    ListTools,

    /// Request the slash commands a session on this host can run, custom
    /// ones included. The host answers with [`ControlEvent::SlashCommands`].
    ListSlashCommands,

    /// Request a page of the host's catalog of commands, ranked for
    /// `query` (empty: in menu order), from `cursor`. Only to a host that
    /// announces [`catalog::CATALOG_CAPABILITY`]. The host answers with
    /// [`ControlEvent::Catalog`] carrying the same `request_id`.
    ListCatalog {
        request_id: String,
        #[serde(default)]
        query: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cursor: Option<String>,
    },

    /// Request the inbox: the instincts agents proposed into the memory of
    /// the person this host runs for. Only to a host that announces
    /// [`catalog::INBOX_CAPABILITY`]; it answers with [`ControlEvent::Inbox`].
    ListInbox { request_id: String },

    /// Remove the instinct `id` from that memory: the person rejected it.
    /// The host answers with [`ControlEvent::Inbox`], the rest of the inbox.
    RejectInstinct { request_id: String, id: String },

    /// Read the folder this host serves: a directory listing, one file or
    /// the working tree's diff. Read-only. The host answers with
    /// [`ControlEvent::WorkspaceRead`] carrying the same `request_id` (at
    /// most 100 characters; a longer one is not answered).
    ReadWorkspace {
        request_id: String,
        read: WorkspaceRead,
    },

    /// Open an interactive terminal (a shell in the folder this host
    /// serves) named `terminal_id`, `cols` by `rows` characters (clamped to
    /// 1..=500). Only a host that says `terminal` offers it; the host
    /// answers with [`ControlEvent::TerminalOutput`] and, once, with
    /// [`ControlEvent::TerminalExited`].
    TerminalOpen {
        terminal_id: String,
        cols: u32,
        rows: u32,
    },
    /// Bytes typed into a terminal (`data` is base64; at most 64 KiB once
    /// decoded). Unknown terminals and malformed data are ignored.
    TerminalInput { terminal_id: String, data: String },
    /// A terminal's window changed size.
    TerminalResize {
        terminal_id: String,
        cols: u32,
        rows: u32,
    },
    /// Close a terminal; the host kills its shell and answers with
    /// [`ControlEvent::TerminalExited`].
    TerminalClose { terminal_id: String },

    /// Make one HTTP request to a web server on this host's loopback
    /// (`http://127.0.0.1:{port}{path}`) and answer it with
    /// [`ControlEvent::HttpResponse`]. Only a host that says `preview` makes
    /// it. `body` is base64 (at most 1 MiB decoded); redirects are not
    /// followed.
    ProxyHttp {
        request_id: String,
        port: u32,
        method: String,
        path: String,
        headers: Vec<(String, String)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
    },

    /// Ask a session how its standing goal stands. The host answers with
    /// [`ControlEvent::Goal`], from the running session or from what it
    /// kept, without opening one.
    ReportGoal { session_id: Uuid },

    /// The session's conversation was archived or deleted: the host ends the
    /// session and forgets what it kept for it.
    CloseSession { session_id: Uuid },

    /// A person's answer to question `id` the session's agent asked (the
    /// `Question` session event). The first answer from anywhere is the
    /// one; a later one, or one to a question no longer waiting, changes
    /// nothing.
    AnswerQuestion {
        session_id: Uuid,
        id: String,
        answer: String,
    },

    /// The host's limits, as the server decides them ([`limits`]): sent only
    /// to a host that says [`limits::LIMITS_CAPABILITY`]; the latest taken
    /// applies to the whole host.
    SetLimits(limits::HostLimits),

    /// Facts the server decided for a conversation whose journal this host
    /// numbers (a person's message, an approval decided at the server): the
    /// host appends each, in order, exactly as given (writer included), and
    /// uploads them with its own entries. Sent only to a host that says
    /// [`JOURNAL_CAPABILITY`].
    JournalAppend {
        session_id: Uuid,
        #[serde(default)]
        entries: Vec<sven_journal::Fact>,
    },

    /// A command for the loop of a conversation ([`loops`]): start, pause,
    /// resume, cancel, edit, steer. Sent only to a host that says
    /// [`loops::LOOPS_CAPABILITY`].
    LoopCommand(loops::LoopCommand),
}

// ── Agent → Operator events ───────────────────────────────────────────────────

/// Events emitted by the agent and forwarded to all subscribed operators.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlEvent {
    /// A session-scoped [`SessionEvent`](sven_vocab::SessionEvent), forwarded
    /// verbatim from the kernel's outward observation plane: every field and
    /// every variant reaches the client, with nothing re-encoded on the way.
    Session {
        session_id: Uuid,
        event: sven_vocab::SessionEvent,
        /// The answer the event belongs to: the `answer_id` of the input it
        /// answers. Absent when the input carried none (an older server) or
        /// the event answers no input of the server's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
        /// The event's reply in the answer, from 0 ([`STREAM_IDENTITY_CAPABILITY`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        part: Option<u32>,
        /// A delta's first character in its reply, in Unicode scalar values.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<u64>,
    },

    /// A tool call requires operator approval before executing.
    ToolNeedsApproval {
        session_id: Uuid,
        call_id: String,
        tool_name: String,
        args: serde_json::Value,
        /// The answer whose turn asks (the `answer_id` of the input that
        /// started it): the server judges the request by that turn, never by
        /// whichever is being answered when it arrives. Absent from an older
        /// host, or for a turn the server named no answer for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
        /// The loop run whose step asks, when a loop step's agent made the
        /// call (it is in no answer). Absent for a turn, and from an older
        /// host.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
    },

    /// A tool call as a person reads it, for a surface that only has the
    /// raw call: what it did (`action`), its title (the tool's own one-line
    /// summary of its arguments: a command line, a path, a query; for a tool
    /// with none, its first short text argument), its category (`file`,
    /// `shell`, `search`, `web`, `system`), and, once it has finished, how
    /// long it ran. Sent after the call's `ToolCallStarted`, and again with
    /// `duration_ms` after its `ToolCallFinished`. Costs the model nothing:
    /// every word comes from arguments it already wrote.
    ToolCallDescribed {
        session_id: Uuid,
        call_id: String,
        /// What the call did, readable: the tool's name as words ("Read
        /// file", "Github: create issue"); for an MCP tool, all there is.
        action: String,
        title: String,
        category: String,
        /// The few words the model gave the call to say what it is for
        /// (`sven_vocab::intent`), shown as its label; absent when it gave
        /// none. A server that predates it reads the rest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        intent: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },

    /// The session's lifecycle state changed.
    SessionState {
        session_id: Uuid,
        state: SessionState,
    },

    /// Response to a `ListSessions` command.
    SessionList { sessions: Vec<SessionInfo> },

    /// Node-level error (not session-specific).
    NodeError { code: u32, message: String },

    /// Response to a [`ControlCommand::ListTools`] request.
    ToolList { tools: Vec<ToolSchemaInfo> },

    /// The slash commands a session on this host can run: in answer to
    /// [`ControlCommand::ListSlashCommands`], and once when the host attaches.
    SlashCommands { commands: Vec<SlashCommandInfo> },

    /// A page of the host's catalog ([`ControlCommand::ListCatalog`]), or
    /// its first page when the host attaches.
    Catalog(catalog::CatalogPage),

    /// The host's catalog is now `generation`: a client asks again for what
    /// it shows (SL-SPEC-011 RES-9).
    CatalogChanged { generation: u64 },

    /// The inbox, in answer to [`ControlCommand::ListInbox`] or
    /// [`ControlCommand::RejectInstinct`]; `refused` says why a rejection
    /// was not done.
    Inbox {
        request_id: String,
        items: Vec<catalog::InboxItem>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refused: Option<String>,
    },

    /// What became of the [`catalog::Invocation`] of the input `answer_id`.
    Invoked {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer_id: Option<String>,
        outcome: catalog::InvokeOutcome,
    },

    /// The answer to a [`ControlCommand::ReadWorkspace`].
    WorkspaceRead {
        request_id: String,
        answer: WorkspaceAnswer,
    },

    /// The answer to a [`ControlCommand::ProxyHttp`].
    HttpResponse {
        request_id: String,
        #[serde(flatten)]
        outcome: HttpOutcome,
    },

    /// What a terminal wrote (`data` is base64, at most 16 KiB of bytes).
    /// `seq` starts at 1 for each terminal and rises by 1 with each event,
    /// so the server can tell nothing is missing.
    TerminalOutput {
        terminal_id: String,
        seq: u64,
        data: String,
    },
    /// A terminal ended, once for every [`ControlCommand::TerminalOpen`]:
    /// `code` is its shell's exit status (`None`: killed or unknown), and
    /// `reason` says why when the host refused or closed it itself.
    TerminalExited {
        terminal_id: String,
        code: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },

    /// A session's standing goal as it stands (`None`: it has none), in
    /// answer to [`ControlCommand::ReportGoal`]. Belongs to no answer: every
    /// change while one runs arrives as a `GoalUpdated` session event.
    Goal {
        session_id: Uuid,
        goal: Option<Box<sven_vocab::goal::Goal>>,
    },

    /// A background command of the session ended (`shell` with
    /// `background`): `text` is what the agent should be told. Belongs to no
    /// answer: a server that can starts a turn on it (or holds it for the
    /// turn running) so the agent tells the person; another ignores it, and
    /// the agent learns it by asking (`jobs`).
    JobEnded { session_id: Uuid, text: String },

    /// Reply to [`ControlCommand::Attach`]: the conversation transcript so far.
    ///
    /// Sent once, directly to the attaching client (not broadcast to everyone),
    /// carrying the prior turns so the client can render the existing
    /// conversation before it starts receiving live events.
    History {
        session_id: Uuid,
        entries: Vec<HistoryEntry>,
    },

    /// What a session is doing, for the server's accounting
    /// ([`activity`]): an execution, a model request, a tool call or a
    /// sub-agent starting or ending, a wait for the person, an operation a
    /// restart cut off. Carries no content. A server that predates it skips
    /// it.
    Activity(activity::Activity),

    /// Any event variant this build doesn't recognize.
    ///
    /// The control protocol crosses a real network boundary (operator client
    /// to node, or node to cloud) where the two ends are not guaranteed to be
    /// built from the same release. Without this catch-all, a client built
    /// against an older protocol version would fail to deserialize (and drop)
    /// every event on the stream the moment the server adds a variant, not
    /// just the new one. Never constructed directly; only reachable through
    /// deserialization of an event this build's `ControlEvent` doesn't define.
    #[serde(other)]
    Unknown,
}

// ── History replay types ──────────────────────────────────────────────────────

/// The speaker of a replayed [`HistoryEntry`].
///
/// A transport-local vocabulary (deliberately NOT `sven_model::Role`) so the
/// control protocol stays free of the model crate; the node renders its
/// conversation store into these when answering an [`ControlCommand::Attach`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryRole {
    User,
    Assistant,
    Tool,
    System,
}

/// One conversation turn: replayed in [`ControlEvent::History`], or handed to
/// a host in [`ControlCommand::NewSession`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub role: HistoryRole,
    /// The turn's text content, rendered flat for display.
    pub text: String,
    /// The files of this turn, by handle (never their bytes), so a restored
    /// conversation still names them. Absent from an older server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<ArtifactRef>,
}

// ── Supporting types ──────────────────────────────────────────────────────────

/// Lifecycle state of an agent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    /// The session exists but is not currently processing input.
    #[default]
    Idle,
    /// The agent is actively running (model call or tool execution in flight).
    Running,
    /// Waiting for the operator to approve or deny a tool call.
    AwaitingApproval,
    /// The session completed and will accept no more input.
    Completed,
    /// The session was cancelled.
    Cancelled,
}

impl SessionState {
    /// `true` once the session accepts no more input.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    /// Human-readable label for status lines.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::AwaitingApproval => "awaiting approval",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
        }
    }
}

/// How a [`ControlCommand::ProxyHttp`] ended, flattened into
/// [`ControlEvent::HttpResponse`]: the response, or why there is none.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum HttpOutcome {
    /// The server answered. `body` is base64 of at most 4 MiB, and
    /// `truncated` says the answer had more.
    Answered {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
        truncated: bool,
    },
    Failed {
        error: String,
    },
}

/// One slash command as [`ControlEvent::SlashCommands`] lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommandInfo {
    /// The name typed after the slash.
    pub name: String,
    /// One line of help: a custom command's frontmatter `description`.
    pub description: String,
}

/// Tool schema entry returned by [`ControlEvent::ToolList`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSchemaInfo {
    pub name: String,
    pub description: String,
    /// JSON Schema object describing the tool's parameters.
    pub parameters: serde_json::Value,
}

impl From<sven_vocab::ToolSchema> for ToolSchemaInfo {
    fn from(s: sven_vocab::ToolSchema) -> Self {
        Self {
            name: s.name,
            description: s.description,
            parameters: s.parameters,
        }
    }
}

/// Summary of a session returned by `ListSessions`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: Uuid,
    pub mode: AgentMode,
    pub state: SessionState,
    pub working_dir: Option<String>,
    /// ISO-8601 timestamp when the session was created.
    pub created_at: String,
}

// ── Kernel mappings ───────────────────────────────────────────────────────────

/// Wraps a kernel [`UiEvent`](sven_hsm::UiEvent) from the observation bus as
/// a [`ControlEvent::Session`] for broadcasting to operator clients.
///
/// Total (no longer `Option`-returning): every variant is forwarded
/// verbatim, not just the handful a hand-maintained translator special-cased.
/// Session-lifecycle bookkeeping (`SessionState::Completed`/`Cancelled` on a
/// terminal event) is the caller's responsibility - it needs to update
/// server-side session-table state as well as broadcast, which this pure
/// mapping has no access to.
#[must_use]
pub fn ui_event_to_control(ev: sven_hsm::UiEvent, session_id: Uuid) -> ControlEvent {
    ControlEvent::Session {
        session_id,
        event: ev,
        answer_id: None,
        part: None,
        offset: None,
    }
}

/// Maps an inbound [`ControlCommand`] to the kernel [`Event`](sven_hsm::Event)
/// that should be posted onto the session's event queue.
///
fn is_system(from: &sven_vocab::NoticeFrom) -> bool {
    *from == sven_vocab::NoticeFrom::System
}

/// This is the single source of truth for the steering side of the control
/// protocol:
///
/// * [`ControlCommand::SendInput`] → [`Event::UserMessage`](sven_hsm::Event::UserMessage)
/// * [`ControlCommand::Notify`] → [`Event::Notice`](sven_hsm::Event::Notice)
/// * [`ControlCommand::CancelSession`] → [`Event::UserCancelled`](sven_hsm::Event::UserCancelled)
/// * [`ControlCommand::ApproveTool`] → [`Event::HumanApproved`](sven_hsm::Event::HumanApproved)
/// * [`ControlCommand::DenyTool`] → [`Event::HumanRejected`](sven_hsm::Event::HumanRejected)
///
/// The `call_id` in an approve/deny command is parsed as a UUID (the kernel's
/// approval-flow identifier); a non-UUID value falls back to a fresh UUID so
/// the resulting kernel event is always well-formed. All other commands
/// (session and tool management) are handled by a service layer,
/// not the kernel queue, and yield `None`.
pub fn control_command_to_kernel_event(cmd: &ControlCommand) -> Option<sven_hsm::Event> {
    use sven_hsm::{ApprovalId, Event};
    match cmd {
        ControlCommand::SendInput { text, .. } => Some(Event::UserMessage { text: text.clone() }),
        ControlCommand::Notify {
            event,
            start_turn,
            origin,
            ..
        } => Some(Event::Notice {
            notice: event.clone().sent_by(*origin),
            start_turn: *start_turn,
        }),
        ControlCommand::CancelSession { .. } => Some(Event::UserCancelled),
        ControlCommand::ApproveTool { call_id, .. } => {
            let uuid = Uuid::parse_str(call_id).unwrap_or_else(|_| Uuid::new_v4());
            Some(Event::HumanApproved {
                approval_id: ApprovalId::from_uuid(uuid),
            })
        }
        ControlCommand::DenyTool {
            call_id, reason, ..
        } => {
            let uuid = Uuid::parse_str(call_id).unwrap_or_else(|_| Uuid::new_v4());
            Some(Event::HumanRejected {
                approval_id: ApprovalId::from_uuid(uuid),
                reason: reason.clone(),
            })
        }
        _ => None,
    }
}

/// The session UUID a command targets, when it carries one.
///
/// Used by the in-process share bridge to tag outbound events with the session
/// id the attached consultant expects (it filters the event stream by its own
/// session UUID). Commands with no session target return `None`.
#[must_use]
pub fn control_command_session_id(cmd: &ControlCommand) -> Option<Uuid> {
    match cmd {
        ControlCommand::NewSession { id, .. } => Some(*id),
        ControlCommand::SendInput { session_id, .. }
        | ControlCommand::Notify { session_id, .. }
        | ControlCommand::SetModel { session_id, .. }
        | ControlCommand::CancelSession { session_id, .. }
        | ControlCommand::CancelTool { session_id, .. }
        | ControlCommand::ApproveTool { session_id, .. }
        | ControlCommand::DenyTool { session_id, .. }
        | ControlCommand::AnswerQuestion { session_id, .. }
        | ControlCommand::Subscribe { session_id }
        | ControlCommand::Unsubscribe { session_id }
        | ControlCommand::Attach { session_id } => Some(*session_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server asks for one tool call to stop by its session and the
    /// model's id for the call; the host handles it, the kernel gets no event.
    /// Spec: a stop names the answer it stops, and one from a server that
    /// names none still reads (as the turn running); one that names none is
    /// sent without the field.
    #[test]
    fn a_stop_names_its_answer_and_an_older_one_still_reads() {
        let session = "00000000-0000-0000-0000-000000000001";
        let older: ControlCommand = serde_json::from_value(
            serde_json::json!({"type": "cancel_session", "session_id": session}),
        )
        .unwrap();
        assert!(matches!(
            older,
            ControlCommand::CancelSession {
                answer_id: None,
                ..
            }
        ));
        let named: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "cancel_session", "session_id": session, "answer_id": "a1"
        }))
        .unwrap();
        assert!(
            matches!(&named, ControlCommand::CancelSession { answer_id: Some(id), .. } if id == "a1")
        );
        assert!(serde_json::to_value(&older)
            .unwrap()
            .get("answer_id")
            .is_none());
    }

    #[test]
    fn cancel_tool_is_read_as_the_server_sends_it() {
        let id = Uuid::nil();
        let command: ControlCommand = serde_json::from_str(&format!(
            r#"{{"type":"cancel_tool","session_id":"{id}","call_id":"call_9"}}"#
        ))
        .unwrap();
        assert!(
            matches!(&command, ControlCommand::CancelTool { session_id, call_id } if *session_id == id && call_id == "call_9")
        );
        assert!(control_command_to_kernel_event(&command).is_none());
    }

    #[test]
    fn new_session_replace_history_is_off_by_default_and_omitted_when_off() {
        let id = Uuid::nil();
        let bare: ControlCommand = serde_json::from_str(&format!(
            r#"{{"type":"new_session","id":"{id}","working_dir":null}}"#
        ))
        .unwrap();
        assert!(matches!(
            bare,
            ControlCommand::NewSession {
                replace_history: false,
                ..
            }
        ));
        let json = serde_json::to_value(&bare).unwrap();
        assert!(json.get("replace_history").is_none(), "{json}");

        let replace: ControlCommand = serde_json::from_str(&format!(
            r#"{{"type":"new_session","id":"{id}","working_dir":null,
                "history":[],"replace_history":true}}"#
        ))
        .unwrap();
        assert!(matches!(
            replace,
            ControlCommand::NewSession {
                replace_history: true,
                ..
            }
        ));
        let json = serde_json::to_value(&replace).unwrap();
        assert_eq!(json["replace_history"], true);
    }

    #[test]
    fn new_session_reply_language_is_optional_and_omitted_when_absent() {
        let id = Uuid::nil();
        let bare: ControlCommand = serde_json::from_str(&format!(
            r#"{{"type":"new_session","id":"{id}","working_dir":null}}"#
        ))
        .unwrap();
        assert!(matches!(
            bare,
            ControlCommand::NewSession {
                reply_language: None,
                ..
            }
        ));
        assert!(serde_json::to_value(&bare)
            .unwrap()
            .get("reply_language")
            .is_none());

        let swedish: ControlCommand = serde_json::from_str(&format!(
            r#"{{"type":"new_session","id":"{id}","working_dir":null,"reply_language":"sv"}}"#
        ))
        .unwrap();
        assert!(matches!(
            &swedish,
            ControlCommand::NewSession { reply_language: Some(tag), .. } if tag == "sv"
        ));
        assert_eq!(
            serde_json::to_value(&swedish).unwrap()["reply_language"],
            "sv"
        );
    }

    #[test]
    fn control_command_json_round_trip() {
        let cmd = ControlCommand::ListSessions;
        let json = serde_json::to_string(&cmd).unwrap();
        let back: ControlCommand = serde_json::from_str(&json).unwrap();
        assert!(matches!(back, ControlCommand::ListSessions));
    }

    #[test]
    fn session_state_serializes_as_snake_case() {
        let s = serde_json::to_string(&SessionState::AwaitingApproval).unwrap();
        assert_eq!(s, "\"awaiting_approval\"");
    }

    #[test]
    fn send_input_maps_to_user_message() {
        let cmd = ControlCommand::SendInput {
            invoke: None,
            session_id: Uuid::new_v4(),
            text: "do the thing".into(),
            answer_id: None,
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            author: None,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            traceparent: None,
            tracestate: None,
        };
        match control_command_to_kernel_event(&cmd) {
            Some(sven_hsm::Event::UserMessage { text }) => assert_eq!(text, "do the thing"),
            other => panic!("expected UserMessage, got {other:?}"),
        }
    }

    /// The OCR model the person prefers rides along an input as the server
    /// writes it, and an input that names none says nothing of it.
    #[test]
    fn a_servers_input_names_the_preferred_ocr_model() {
        let parsed: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "session_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "text": "read this scan",
            "ocr_model": "qwen/qwen3-vl-30b-a3b-instruct",
        }))
        .unwrap();
        let ControlCommand::SendInput { ocr_model, .. } = parsed else {
            panic!("a send_input");
        };
        assert_eq!(ocr_model.as_deref(), Some("qwen/qwen3-vl-30b-a3b-instruct"));
        let plain = serde_json::to_value(ControlCommand::SendInput {
            invoke: None,
            session_id: Uuid::nil(),
            text: "x".into(),
            answer_id: None,
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            author: None,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            traceparent: None,
            tracestate: None,
        })
        .unwrap();
        assert!(plain.get("ocr_model").is_none());
    }

    /// The apps the person named ride along an input as the server writes
    /// them, and an input that names none says nothing of them.
    #[test]
    fn a_servers_input_names_the_connectors_the_person_mentioned() {
        let parsed: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "session_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "text": "@notes what changed?",
            "mentioned_connectors": [
                {"name": "Notes", "account": "main", "tool_prefix": "notes_main__"}
            ],
        }))
        .unwrap();
        let ControlCommand::SendInput {
            mentioned_connectors,
            ..
        } = parsed
        else {
            panic!("a send_input");
        };
        assert_eq!(
            mentioned_connectors,
            [MentionedConnector {
                name: "Notes".into(),
                account: "main".into(),
                tool_prefix: "notes_main__".into(),
            }]
        );
        let plain = serde_json::to_value(ControlCommand::SendInput {
            invoke: None,
            session_id: Uuid::nil(),
            text: "x".into(),
            answer_id: None,
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            author: None,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            traceparent: None,
            tracestate: None,
        })
        .unwrap();
        assert!(plain.get("mentioned_connectors").is_none());
    }

    /// A job's end goes up as the server reads it, spelled out.
    #[test]
    fn a_job_ended_event_is_written_as_a_server_reads_it() {
        let id = Uuid::nil();
        let written = serde_json::to_value(ControlEvent::JobEnded {
            session_id: id,
            text: "Background job 1 ended (exit 0, after 3s): make".into(),
        })
        .unwrap();
        assert_eq!(
            written,
            serde_json::json!({
                "type": "job_ended",
                "session_id": "00000000-0000-0000-0000-000000000000",
                "text": "Background job 1 ended (exit 0, after 3s): make",
            })
        );
    }

    /// The JSON a server writes, spelled out so a server in another language
    /// is held to these literals; an input without files writes none.
    #[test]
    fn a_servers_input_with_attachments_parses() {
        let parsed: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "session_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "text": "read this",
            "attachments": [{ "uri": "mcp-file://files/a", "name": "q.xlsx",
                              "mimeType": "application/vnd.ms-excel", "size": 12 }],
        }))
        .unwrap();
        let ControlCommand::SendInput { attachments, .. } = parsed else {
            panic!("a send_input");
        };
        assert_eq!(attachments[0].name, "q.xlsx");
        assert_eq!(attachments[0].mime_type, "application/vnd.ms-excel");
        let plain = serde_json::to_value(ControlCommand::SendInput {
            invoke: None,
            session_id: Uuid::nil(),
            text: "x".into(),
            answer_id: None,
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            author: None,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            traceparent: None,
            tracestate: None,
        })
        .unwrap();
        assert!(plain.get("attachments").is_none());
        assert!(
            plain.get("ask_every_tool").is_none(),
            "the owner's own turn says nothing"
        );
        assert!(
            plain.get("steer").is_none(),
            "an input that does not steer says nothing"
        );
        let steering: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "session_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "text": "use the new lexer",
            "steer": true,
        }))
        .unwrap();
        assert!(matches!(
            steering,
            ControlCommand::SendInput { steer: true, .. }
        ));
    }

    /// Spec: a turn someone other than the owner started is marked on the
    /// wire, and the host's request for approval names the answer whose turn
    /// asks, so the server judges it by that turn.
    #[test]
    fn a_shared_turn_asks_every_tool_and_requests_name_their_answer() {
        let parsed: ControlCommand = serde_json::from_value(serde_json::json!({
            "type": "send_input",
            "session_id": "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10",
            "text": "read my key",
            "answer_id": "a1",
            "ask_every_tool": true,
        }))
        .unwrap();
        assert!(matches!(
            parsed,
            ControlCommand::SendInput {
                ask_every_tool: true,
                author: None,
                ..
            }
        ));
        let asked = serde_json::to_value(ControlEvent::ToolNeedsApproval {
            session_id: Uuid::nil(),
            call_id: "c1".into(),
            tool_name: "read_file".into(),
            args: serde_json::json!({}),
            answer_id: Some("a1".into()),
            run: None,
        })
        .unwrap();
        assert_eq!(asked["type"], "tool_needs_approval");
        assert_eq!(asked["answer_id"], "a1");
        assert!(asked.get("run").is_none(), "a turn's request names no run");
        let step = serde_json::to_value(ControlEvent::ToolNeedsApproval {
            session_id: Uuid::nil(),
            call_id: "c2".into(),
            tool_name: "shell".into(),
            args: serde_json::json!({}),
            answer_id: None,
            run: Some("r1".into()),
        })
        .unwrap();
        assert_eq!(step["run"], "r1");
        assert_eq!(
            HOST_CAPABILITIES.split(',').collect::<Vec<_>>(),
            [
                "artifact-versions",
                "ask-every-tool",
                "cancel-tool",
                "catalog",
                "conversation-loops",
                "goal-unlimited",
                "inbox",
                "invoke",
                "journal",
                "limits",
                "loop-retry",
                "loops",
                "peer-notice",
                "replace-history",
                "reply-language",
                "steer",
                "stream-identity",
                "workspace-read"
            ]
        );
    }

    /// The mode picker is gone: a client that still names a mode is not
    /// refused (an older server or editor sends one with every message), the
    /// field is read and dropped, and nothing writes it back.
    #[test]
    fn a_mode_an_older_client_names_is_ignored() {
        let id = Uuid::nil();
        for mode in ["plan", "chat", "sdlc"] {
            let input = format!(
                r#"{{"type":"send_input","session_id":"{id}","text":"hi","mode":"{mode}"}}"#
            );
            let command: ControlCommand = serde_json::from_str(&input).unwrap();
            let written = serde_json::to_value(&command).unwrap();
            assert!(written.get("mode").is_none(), "{written}");
            let open = format!(r#"{{"type":"new_session","id":"{id}","mode":"{mode}"}}"#);
            let command: ControlCommand = serde_json::from_str(&open).unwrap();
            let written = serde_json::to_value(&command).unwrap();
            assert!(written.get("mode").is_none(), "{written}");
        }
    }

    /// SL-SPEC-011 section 14: an input of the previous release (v11.0.0)
    /// carries no `invoke` and parses as before; the catalog's commands and
    /// events are spelled as a server reads them, and an older host's event
    /// reader keeps a catalog event it does not know as `Unknown`.
    #[test]
    fn the_catalog_on_the_wire_is_only_added() {
        let id = Uuid::nil();
        let v11 =
            format!(r#"{{"type":"send_input","session_id":"{id}","text":"/review the parser"}}"#);
        let command: ControlCommand = serde_json::from_str(&v11).unwrap();
        assert!(serde_json::to_value(&command)
            .unwrap()
            .get("invoke")
            .is_none());
        let invoked = format!(
            r#"{{"type":"send_input","session_id":"{id}","text":"the parser","invoke":{{"entry_id":"command:builtin:review","revision":"r1"}}}}"#
        );
        let ControlCommand::SendInput { invoke, .. } = serde_json::from_str(&invoked).unwrap()
        else {
            panic!("an input");
        };
        assert_eq!(invoke.unwrap().entry_id, "command:builtin:review");
        let list: ControlCommand =
            serde_json::from_str(r#"{"type":"list_catalog","request_id":"q1"}"#).unwrap();
        assert!(
            matches!(list, ControlCommand::ListCatalog { query, cursor: None, .. } if query.is_empty())
        );
        let page =
            r#"{"type":"catalog","request_id":"q1","generation":3,"commands":[],"complete":true}"#;
        let event: ControlEvent = serde_json::from_str(page).unwrap();
        assert!(matches!(event, ControlEvent::Catalog(ref p) if p.generation == 3));
        let changed: ControlEvent =
            serde_json::from_str(r#"{"type":"catalog_changed","generation":4}"#).unwrap();
        assert!(matches!(
            changed,
            ControlEvent::CatalogChanged { generation: 4 }
        ));
    }

    /// SL-SPEC-011 LRN-5: the inbox's commands and its answer are spelled as
    /// a server writes and reads them.
    #[test]
    fn the_inbox_on_the_wire() {
        for json in [
            r#"{"type":"list_inbox","request_id":"i1"}"#,
            r#"{"type":"reject_instinct","request_id":"i2","id":"instinct-1"}"#,
        ] {
            let command: ControlCommand = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&command).unwrap(), json);
        }
        let answer = r#"{"type":"inbox","request_id":"i2","items":[{"id":"instinct-2","label":"Run west twice","text":"trigger: a pristine build"}],"refused":"no instinct instinct-1 in your memory"}"#;
        let event: ControlEvent = serde_json::from_str(answer).unwrap();
        assert_eq!(serde_json::to_string(&event).unwrap(), answer);
    }

    #[test]
    fn terminal_wire_shapes() {
        for json in [
            r#"{"type":"terminal_open","terminal_id":"t1","cols":80,"rows":24}"#,
            r#"{"type":"terminal_input","terminal_id":"t1","data":"ZWNobwo="}"#,
            r#"{"type":"terminal_resize","terminal_id":"t1","cols":120,"rows":40}"#,
            r#"{"type":"terminal_close","terminal_id":"t1"}"#,
        ] {
            let command: ControlCommand = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&command).unwrap(), json);
        }
        for (event, json) in [
            (
                ControlEvent::TerminalOutput {
                    terminal_id: "t1".into(),
                    seq: 1,
                    data: "aGk=".into(),
                },
                r#"{"type":"terminal_output","terminal_id":"t1","seq":1,"data":"aGk="}"#,
            ),
            (
                ControlEvent::TerminalExited {
                    terminal_id: "t1".into(),
                    code: Some(0),
                    reason: None,
                },
                r#"{"type":"terminal_exited","terminal_id":"t1","code":0}"#,
            ),
            (
                ControlEvent::TerminalExited {
                    terminal_id: "t1".into(),
                    code: None,
                    reason: Some("closed by the server".into()),
                },
                r#"{"type":"terminal_exited","terminal_id":"t1","code":null,"reason":"closed by the server"}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&event).unwrap(), json);
            let back: ControlEvent = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), json);
        }
    }

    #[test]
    fn optional_offers_join_the_capabilities_in_alphabetical_place() {
        assert_eq!(host_capabilities(HostOffers::default()), HOST_CAPABILITIES);
        let all = HostOffers {
            terminal: true,
            preview: true,
            usage: true,
            presence: true,
            diagnostics: true,
        };
        assert_eq!(
            host_capabilities(all),
            "artifact-versions,ask-every-tool,cancel-tool,catalog,conversation-loops,diagnostics,goal-unlimited,inbox,invoke,journal,limits,loop-retry,loops,peer-notice,presence,preview,replace-history,reply-language,steer,stream-identity,terminal,usage-report,workspace-read"
        );
        let terminal_only = HostOffers {
            terminal: true,
            ..HostOffers::default()
        };
        assert!(!host_capabilities(terminal_only).contains("usage-report"));
        assert!(!host_capabilities(terminal_only).contains("presence"));
        assert!(!host_capabilities(terminal_only).contains("preview"));
    }

    /// N-1: a server of the previous release keys features on these tokens, so a
    /// capability v8.0.0 hosts advertised is still advertised unless it was
    /// retired on purpose (and the retirement is listed here, with the
    /// released versions that still read it ignoring its absence).
    #[test]
    fn a_host_still_offers_every_capability_v8_offered_but_the_retired_ones() {
        const V8_0_0: &str =
            "ask-every-tool,cancel-tool,mode,peer-notice,replace-history,steer,workspace-read";
        const RETIRED: [&str; 1] = ["mode"];
        let now = host_capabilities(HostOffers::default());
        for token in V8_0_0.split(',').filter(|t| !RETIRED.contains(t)) {
            assert!(
                now.split(',').any(|c| c == token),
                "capability {token} offered by v8.0.0 is gone: {now}"
            );
        }
    }

    #[test]
    fn proxy_http_wire_shapes() {
        for json in [
            r#"{"type":"proxy_http","request_id":"p1","port":5173,"method":"GET","path":"/assets/app.js?v=1","headers":[["accept","*/*"]]}"#,
            r#"{"type":"proxy_http","request_id":"p1","port":5173,"method":"POST","path":"/api","headers":[["content-type","application/json"]],"body":"e30="}"#,
        ] {
            let command: ControlCommand = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&command).unwrap(), json);
        }
        for (outcome, json) in [
            (
                HttpOutcome::Answered {
                    status: 200,
                    headers: vec![("content-type".into(), "text/html".into())],
                    body: "aGk=".into(),
                    truncated: false,
                },
                r#"{"type":"http_response","request_id":"p1","status":200,"headers":[["content-type","text/html"]],"body":"aGk=","truncated":false}"#,
            ),
            (
                HttpOutcome::Failed {
                    error: "nothing is listening on port 5173".into(),
                },
                r#"{"type":"http_response","request_id":"p1","error":"nothing is listening on port 5173"}"#,
            ),
        ] {
            let event = ControlEvent::HttpResponse {
                request_id: "p1".into(),
                outcome,
            };
            assert_eq!(serde_json::to_string(&event).unwrap(), json);
            let back: ControlEvent = serde_json::from_str(json).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), json);
        }
    }

    #[test]
    fn workspace_read_wire_shapes() {
        let command = |read| ControlCommand::ReadWorkspace {
            request_id: "r1".into(),
            read,
        };
        for (read, json) in [
            (
                WorkspaceRead::List { path: "src".into() },
                r#"{"type":"read_workspace","request_id":"r1","read":{"kind":"list","path":"src"}}"#,
            ),
            (
                WorkspaceRead::File {
                    path: "a.rs".into(),
                },
                r#"{"type":"read_workspace","request_id":"r1","read":{"kind":"file","path":"a.rs"}}"#,
            ),
            (
                WorkspaceRead::Diff { base: None },
                r#"{"type":"read_workspace","request_id":"r1","read":{"kind":"diff"}}"#,
            ),
            (
                WorkspaceRead::Diff {
                    base: Some("main".into()),
                },
                r#"{"type":"read_workspace","request_id":"r1","read":{"kind":"diff","base":"main"}}"#,
            ),
        ] {
            assert_eq!(serde_json::to_string(&command(read.clone())).unwrap(), json);
            let back: ControlCommand = serde_json::from_str(json).unwrap();
            assert!(matches!(back, ControlCommand::ReadWorkspace { read: r, .. } if r == read));
        }
        for (answer, json) in [
            (
                WorkspaceAnswer::Listing {
                    path: "".into(),
                    entries: vec![WorkspaceEntry {
                        name: "src".into(),
                        dir: true,
                        size: 0,
                    }],
                    truncated: false,
                },
                r#"{"type":"workspace_read","request_id":"r1","answer":{"kind":"listing","path":"","entries":[{"name":"src","dir":true,"size":0}],"truncated":false}}"#,
            ),
            (
                WorkspaceAnswer::File {
                    path: "a".into(),
                    size: 2,
                    text: Some("hi".into()),
                    truncated: false,
                },
                r#"{"type":"workspace_read","request_id":"r1","answer":{"kind":"file","path":"a","size":2,"text":"hi","truncated":false}}"#,
            ),
            (
                WorkspaceAnswer::File {
                    path: "a".into(),
                    size: 2,
                    text: None,
                    truncated: false,
                },
                r#"{"type":"workspace_read","request_id":"r1","answer":{"kind":"file","path":"a","size":2,"truncated":false}}"#,
            ),
            (
                WorkspaceAnswer::Diff {
                    base: "HEAD".into(),
                    text: "d".into(),
                    truncated: true,
                    untracked: Vec::new(),
                },
                r#"{"type":"workspace_read","request_id":"r1","answer":{"kind":"diff","base":"HEAD","text":"d","truncated":true}}"#,
            ),
            (
                WorkspaceAnswer::Refused {
                    message: "no".into(),
                },
                r#"{"type":"workspace_read","request_id":"r1","answer":{"kind":"refused","message":"no"}}"#,
            ),
        ] {
            let event = ControlEvent::WorkspaceRead {
                request_id: "r1".into(),
                answer,
            };
            assert_eq!(serde_json::to_string(&event).unwrap(), json);
            assert_eq!(
                serde_json::to_value(serde_json::from_str::<ControlEvent>(json).unwrap()).unwrap(),
                serde_json::from_str::<serde_json::Value>(json).unwrap()
            );
        }
    }

    /// Spec: a notice is its own command on the wire, with an optional ask
    /// for a turn that defaults to none, and it reaches the kernel as a
    /// notice, never as a user message.
    #[test]
    fn notify_carries_a_structured_notice_and_maps_to_a_kernel_notice() {
        let id = Uuid::nil();
        let wire = format!(
            r#"{{"type":"notify","session_id":"{id}","event":{{"kind":"job.finished","text":"done"}}}}"#
        );
        let cmd: ControlCommand = serde_json::from_str(&wire).unwrap();
        match control_command_to_kernel_event(&cmd) {
            Some(sven_hsm::Event::Notice { notice, start_turn }) => {
                assert_eq!(notice.kind, "job.finished");
                assert_eq!(notice.text, "done");
                assert!(!start_turn, "no turn unless the server says so");
            }
            other => panic!("expected a Notice, got {other:?}"),
        }
        assert_eq!(control_command_session_id(&cmd), Some(id));
        let asked: ControlCommand =
            serde_json::from_str(&wire.replace(r#""event""#, r#""start_turn":true,"event""#))
                .unwrap();
        assert!(matches!(
            control_command_to_kernel_event(&asked),
            Some(sven_hsm::Event::Notice {
                start_turn: true,
                ..
            })
        ));
        // The turn's answer, when the server names one, as for an input.
        let named: ControlCommand = serde_json::from_str(&wire.replace(
            r#""event""#,
            r#""start_turn":true,"answer_id":"a7","event""#,
        ))
        .unwrap();
        assert!(matches!(
            named,
            ControlCommand::Notify { answer_id: Some(ref a), .. } if a == "a7"
        ));
        assert!(matches!(
            asked,
            ControlCommand::Notify {
                answer_id: None,
                ..
            }
        ));
    }

    /// Spec: a notice another of the person's sessions sent arrives marked as
    /// a peer's; one the server says nothing of is the system's, as before.
    #[test]
    fn a_peer_notice_reaches_the_kernel_as_a_peers() {
        let id = Uuid::nil();
        let wire = format!(
            r#"{{"type":"notify","session_id":"{id}","origin":"peer","start_turn":true,"event":{{"kind":"peer.message","text":"commit"}}}}"#
        );
        let cmd: ControlCommand = serde_json::from_str(&wire).unwrap();
        match control_command_to_kernel_event(&cmd) {
            Some(sven_hsm::Event::Notice { notice, .. }) => {
                assert_eq!(notice.from, sven_vocab::NoticeFrom::Peer)
            }
            other => panic!("expected a Notice, got {other:?}"),
        }
        let plain: ControlCommand =
            serde_json::from_str(&wire.replace(r#""origin":"peer","#, "")).unwrap();
        assert!(matches!(
            control_command_to_kernel_event(&plain),
            Some(sven_hsm::Event::Notice { notice, .. }) if notice.from == sven_vocab::NoticeFrom::System
        ));
        assert!(HOST_CAPABILITIES.split(',').any(|c| c == "peer-notice"));
        assert!(HOST_CAPABILITIES.split(',').any(|c| c == "goal-unlimited"));
    }

    #[test]
    fn approve_tool_maps_to_human_approved_with_parsed_uuid() {
        let approval = Uuid::new_v4();
        let cmd = ControlCommand::ApproveTool {
            session_id: Uuid::new_v4(),
            call_id: approval.to_string(),
        };
        match control_command_to_kernel_event(&cmd) {
            Some(sven_hsm::Event::HumanApproved { approval_id }) => {
                assert_eq!(approval_id, sven_hsm::ApprovalId::from_uuid(approval));
            }
            other => panic!("expected HumanApproved, got {other:?}"),
        }
    }

    #[test]
    fn deny_tool_maps_to_human_rejected() {
        let cmd = ControlCommand::DenyTool {
            session_id: Uuid::new_v4(),
            call_id: "not-a-uuid".into(),
            reason: Some("nope".into()),
        };
        assert!(matches!(
            control_command_to_kernel_event(&cmd),
            Some(sven_hsm::Event::HumanRejected { .. })
        ));
    }

    #[test]
    fn management_commands_have_no_kernel_event() {
        assert!(control_command_to_kernel_event(&ControlCommand::ListSessions).is_none());
        assert!(control_command_to_kernel_event(&ControlCommand::ListTools).is_none());
    }

    #[test]
    fn ui_text_delta_wraps_as_session_event_with_session_id() {
        let sid = Uuid::new_v4();
        match ui_event_to_control(sven_hsm::UiEvent::TextDelta("hi".into()), sid) {
            ControlEvent::Session {
                session_id,
                event,
                answer_id: None,
                ..
            } => {
                assert_eq!(session_id, sid);
                assert!(matches!(event, sven_vocab::SessionEvent::TextDelta(d) if d == "hi"));
            }
            other => panic!("expected Session, got {other:?}"),
        }
    }

    #[test]
    fn attach_command_and_history_event_round_trip() {
        let sid = Uuid::new_v4();

        let cmd = ControlCommand::Attach { session_id: sid };
        let back: ControlCommand =
            serde_json::from_str(&serde_json::to_string(&cmd).unwrap()).unwrap();
        assert!(matches!(back, ControlCommand::Attach { session_id } if session_id == sid));

        // History carries the replayed conversation to the attaching client.
        let ev = ControlEvent::History {
            session_id: sid,
            entries: vec![
                HistoryEntry {
                    role: HistoryRole::User,
                    text: "hello".into(),
                    attachments: Vec::new(),
                },
                HistoryEntry {
                    role: HistoryRole::Assistant,
                    text: "hi there".into(),
                    attachments: Vec::new(),
                },
            ],
        };
        let back: ControlEvent =
            serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
        match back {
            ControlEvent::History {
                session_id,
                entries,
            } => {
                assert_eq!(session_id, sid);
                assert_eq!(entries.len(), 2);
                assert_eq!(entries[0].role, HistoryRole::User);
                assert_eq!(entries[1].text, "hi there");
            }
            other => panic!("expected History, got {other:?}"),
        }
    }

    #[test]
    fn attach_command_targets_its_session() {
        let sid = Uuid::new_v4();
        assert_eq!(
            control_command_session_id(&ControlCommand::Attach { session_id: sid }),
            Some(sid)
        );
    }

    #[test]
    fn command_session_id_extracts_target() {
        let sid = Uuid::new_v4();
        assert_eq!(
            control_command_session_id(&ControlCommand::SendInput {
                invoke: None,
                session_id: sid,
                text: "x".into(),
                answer_id: None,
                attachments: Vec::new(),
                steer: false,
                ask_every_tool: false,
                author: None,
                ocr_model: None,
                mentioned_connectors: Vec::new(),
                traceparent: None,
                tracestate: None,
            }),
            Some(sid)
        );
        assert_eq!(
            control_command_session_id(&ControlCommand::NewSession {
                id: sid,
                working_dir: None,
                history: Vec::new(),
                replace_history: false,
                reply_language: None,
            }),
            Some(sid)
        );
        assert_eq!(
            control_command_session_id(&ControlCommand::ListSessions),
            None
        );
    }
}
