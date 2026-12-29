// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The host's supervisor of its sessions: hands each command to its
//! session's actor without ever waiting on one, starts an actor on first
//! sight and again after it died, and stops one that stopped taking its
//! commands, so no conversation can hold up another.
//!
//! It also keeps only the conversations in use connected: one nobody has
//! written to for [`RELEASE_AFTER`] is released (its record kept, its next
//! message opens it again), and a full host makes room for a new one by
//! releasing the one idle longest. A session whose turn runs (a tool, an
//! approval waited on) or whose background commands still run is never
//! released: releasing it would kill those commands unseen.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sven_control::{ControlCommand, ControlEvent, SessionState};
use sven_machines::AgentEvent;
use sven_tool_api::Permission;
use sven_vocab::TraceContext;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::answers::Input;
use super::commands::NoticeTurn;
use super::upload::Upload;
use super::{
    instincts, slash, workspace_read, SessionActor, SessionCommand, SessionContext, SESSION_QUEUE,
};

/// Owns the sessions: starts each one's actor on first sight and hands it its
/// commands. The host takes no input of its own: a person writes to a
/// conversation from wherever it is open (`sven rc attach`, the server).
pub(super) async fn router(mut rx: mpsc::Receiver<ControlCommand>, context: Arc<SessionContext>) {
    let mut sessions: HashMap<Uuid, Mailbox> = HashMap::new();
    resume_kept_loops(&mut sessions, &context);
    let mut check = tokio::time::interval(RELEASE_CHECK);
    loop {
        tokio::select! {
            command = rx.recv() => match command {
                Some(command) => route(command, &mut sessions, &context).await,
                None => break,
            },
            _ = check.tick() => release_idle(&mut sessions, Instant::now()),
            // The environment's tools changed: every idle session opens again
            // with the tools there are now.
            () = context.environment.changed.notified() => release_idle_now(&mut sessions),
        }
    }
}

/// A host that restarted starts the sessions whose loop run it kept, so each
/// run goes on from its last checkpoint without waiting for the server to
/// write to its conversation (SL-SPEC-002 RUN-8).
fn resume_kept_loops(sessions: &mut HashMap<Uuid, Mailbox>, context: &Arc<SessionContext>) {
    for id in context.sessions.unfinished_loops() {
        if !room_for_one_more(sessions) {
            tracing::warn!("session {id}: its loop run is not resumed, the host is full");
            continue;
        }
        let actor = Mailbox::start(id, context);
        if actor.commands.try_send(SessionCommand::ResumeLoop).is_ok() {
            sessions.insert(id, actor);
        }
    }
}

/// Keeps the limits the server set for this host: the latest taken applies
/// to every session here ([`sven_control::limits`]): the sub-agent slots
/// and the document processing budget.
fn set_limits(context: &SessionContext, limits: sven_control::limits::HostLimits) {
    let max = limits.subagents_max;
    if context.subagent_slots.limit() != max {
        match max {
            Some(n) => crate::console::say!("The server allows {n} sub-agent(s) at once here."),
            None => crate::console::say!("The server sets no limit on sub-agents here."),
        }
    }
    context.subagent_slots.set_limit(max);
    let budget = &context.document_budget;
    let documents = (limits.documents_max, limits.document_memory_mb);
    if (budget.documents_max(), budget.worker_memory_mb()) != documents {
        match documents {
            (None, None) => crate::console::say!("The server sets no document budget here."),
            (most, memory) => crate::console::say!(
                "The server's document budget here: {} conversion(s) at once, {} a worker.",
                most.map_or_else(|| "any".to_string(), |n| n.to_string()),
                memory.map_or_else(
                    || "the host's own memory limit".to_string(),
                    |mb| format!("{mb} MiB")
                ),
            ),
        }
    }
    budget.set(limits.documents_max, limits.document_memory_mb);
}

/// How long a session nobody has written to stays connected.
const RELEASE_AFTER: Duration = Duration::from_secs(10 * 60);

/// How often the router looks for sessions to release.
const RELEASE_CHECK: Duration = Duration::from_secs(60);

/// What a session's actor tells the router about itself: whether a turn
/// runs, whether background commands of it run, and when it was last in use.
pub(super) struct Activity {
    working: AtomicBool,
    /// Its background commands end with it, so it is in use while one runs.
    jobs_running: AtomicBool,
    /// Its loop's run has not ended (running or paused): it lives with the
    /// session, so the session is in use.
    loop_active: AtomicBool,
    last: Mutex<Instant>,
}

impl Default for Activity {
    fn default() -> Self {
        Self {
            working: AtomicBool::new(false),
            jobs_running: AtomicBool::new(false),
            loop_active: AtomicBool::new(false),
            last: Mutex::new(Instant::now()),
        }
    }
}

impl Activity {
    /// A turn started (true) or ended (false); either way it is in use now.
    pub(super) fn set_working(&self, working: bool) {
        self.working.store(working, Ordering::Release);
        self.touch();
    }

    /// Background commands of it run (true) or none does any more (false);
    /// either way it is in use now.
    /// Answers whether that changed.
    pub(super) fn set_jobs_running(&self, running: bool) -> bool {
        let was = self.jobs_running.swap(running, Ordering::AcqRel);
        self.touch();
        was != running
    }

    /// Whether its loop's run has not ended.
    pub(super) fn loop_active(&self) -> bool {
        self.loop_active.load(Ordering::Acquire)
    }

    /// Its loop's run has not ended (true) or has (false).
    pub(super) fn set_loop_active(&self, active: bool) {
        self.loop_active.store(active, Ordering::Release);
        self.touch();
    }

    /// In use now.
    pub(super) fn touch(&self) {
        self.set_last(Instant::now());
    }

    fn set_last(&self, at: Instant) {
        *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = at;
    }

    /// How long it has been idle, or `None` while a turn or a background
    /// command of it runs.
    pub(super) fn idle_for(&self, now: Instant) -> Option<Duration> {
        if self.working.load(Ordering::Acquire)
            || self.jobs_running.load(Ordering::Acquire)
            || self.loop_active.load(Ordering::Acquire)
        {
            return None;
        }
        let last = *self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Some(now.saturating_duration_since(last))
    }
}

/// Releases every session idle for [`RELEASE_AFTER`]: it saves its record and
/// ends, so it holds no agent; its next message starts it again from that
/// record. A session whose turn or background command runs is left alone,
/// however long it runs.
fn release_idle(sessions: &mut HashMap<Uuid, Mailbox>, now: Instant) {
    let idle: Vec<Uuid> = sessions
        .iter()
        .filter(|(_, actor)| {
            actor
                .activity
                .idle_for(now)
                .is_some_and(|idle| idle >= RELEASE_AFTER)
        })
        .map(|(id, _)| *id)
        .collect();
    for id in idle {
        release(sessions, id);
    }
}

/// Releases every session not in use (no turn, no background command
/// running), at once.
fn release_idle_now(sessions: &mut HashMap<Uuid, Mailbox>) {
    let now = Instant::now();
    let idle: Vec<Uuid> = sessions
        .iter()
        .filter(|(_, actor)| actor.activity.idle_for(now).is_some())
        .map(|(id, _)| *id)
        .collect();
    for id in idle {
        release(sessions, id);
    }
}

/// Lets session `id` go: it saves its record and ends. One that cannot take
/// the command is stopped instead; its record is as it last saved it.
fn release(sessions: &mut HashMap<Uuid, Mailbox>, id: Uuid) {
    if let Some(actor) = sessions.remove(&id) {
        tracing::debug!("session {id}: released");
        if actor.commands.try_send(SessionCommand::Release).is_err() {
            actor.task.abort();
        }
    }
}

/// Hands `command` to its session, starting the session's actor when this is
/// the first the host hears of it.
async fn route(
    command: ControlCommand,
    sessions: &mut HashMap<Uuid, Mailbox>,
    context: &Arc<SessionContext>,
) {
    let (session_id, message) = match command {
        ControlCommand::NewSession {
            id,
            history,
            replace_history,
            reply_language,
            ..
        } => (
            id,
            SessionCommand::Open {
                history,
                replace: replace_history,
                reply_language,
            },
        ),
        ControlCommand::SetModel { session_id, model } => {
            (session_id, SessionCommand::Model(model))
        }
        ControlCommand::SendInput {
            invoke,
            session_id,
            text,
            answer_id,
            attachments,
            steer,
            ask_every_tool,
            author: _,
            ocr_model,
            mentioned_connectors,
            traceparent,
            tracestate,
        } => (
            session_id,
            SessionCommand::Input(Input {
                text,
                answer_id,
                attachments,
                steer,
                ask_every_tool,
                ocr_model,
                mentioned_connectors,
                // An unusable context is no reason to refuse the input: the
                // turn starts a trace of its own.
                trace: traceparent
                    .and_then(|parent| TraceContext::parse(&parent, tracestate.as_deref()).ok()),
                invoke,
            }),
        ),
        ControlCommand::Notify {
            session_id,
            event,
            start_turn,
            answer_id,
            origin,
        } => {
            if let Err(e) = event.validate() {
                tracing::warn!("session {session_id}: a notice was refused: {e}");
                return;
            }
            let turn = if start_turn {
                NoticeTurn::Now { answer_id }
            } else {
                NoticeTurn::Later
            };
            (
                session_id,
                SessionCommand::Notice(event.sent_by(origin), turn),
            )
        }
        ControlCommand::CancelSession {
            session_id,
            answer_id,
        } => (session_id, SessionCommand::Cancel(answer_id)),
        ControlCommand::CancelTool {
            session_id,
            call_id,
        } => (session_id, SessionCommand::CancelTool(call_id)),
        ControlCommand::ReportGoal { session_id } => (session_id, SessionCommand::ReportGoal),
        ControlCommand::ApproveTool {
            session_id,
            call_id,
        } => (
            session_id,
            SessionCommand::Decide {
                call_id,
                answer: Permission::Allowed,
            },
        ),
        ControlCommand::DenyTool {
            session_id,
            call_id,
            reason,
        } => (
            session_id,
            SessionCommand::Decide {
                call_id,
                answer: Permission::Denied { reason },
            },
        ),
        ControlCommand::AnswerQuestion {
            session_id,
            id,
            answer,
        } => {
            // The first answer from anywhere; a later one changes nothing.
            context.questions.answer(session_id, &id, answer);
            return;
        }
        ControlCommand::ListSlashCommands => {
            list_slash_commands(context);
            return;
        }
        ControlCommand::ListCatalog {
            request_id,
            query,
            cursor,
        } => {
            list_catalog(context, Some(request_id), &query, cursor.as_deref());
            return;
        }
        ControlCommand::ListInbox { request_id } => {
            instincts::spawn(context, request_id, None);
            return;
        }
        ControlCommand::RejectInstinct { request_id, id } => {
            instincts::spawn(context, request_id, Some(id));
            return;
        }
        ControlCommand::ReadWorkspace { request_id, read } => {
            workspace_read::spawn(context, request_id, read);
            return;
        }
        ControlCommand::ProxyHttp {
            request_id,
            port,
            method,
            path,
            headers,
            body,
        } => {
            let request = super::preview::Request {
                port,
                method,
                path,
                headers,
                body,
            };
            context
                .previews
                .relay(&context.uploads, request_id, request);
            return;
        }
        ControlCommand::TerminalOpen {
            terminal_id,
            cols,
            rows,
        } => {
            context.terminals.open(
                &context.uploads,
                &context.working_dir,
                terminal_id,
                cols,
                rows,
            );
            return;
        }
        ControlCommand::TerminalInput { terminal_id, data } => {
            context.terminals.input(&terminal_id, &data);
            return;
        }
        ControlCommand::TerminalResize {
            terminal_id,
            cols,
            rows,
        } => {
            context.terminals.resize(&terminal_id, cols, rows);
            return;
        }
        ControlCommand::TerminalClose { terminal_id } => {
            context.terminals.close(&terminal_id);
            return;
        }
        ControlCommand::SetLimits(limits) => {
            set_limits(context, limits);
            return;
        }
        ControlCommand::JournalAppend {
            session_id,
            entries,
        } => (session_id, SessionCommand::JournalAppend(entries)),
        ControlCommand::LoopCommand(command) => (command.session_id, SessionCommand::Loop(command)),
        ControlCommand::CloseSession { session_id } => {
            // A session this run started ends itself; one it never started
            // has only what an earlier run kept.
            match sessions.remove(&session_id) {
                // A session that cannot take its close is stopped instead.
                Some(actor) => {
                    if actor.commands.try_send(SessionCommand::Close).is_err() {
                        actor.task.abort();
                    }
                }
                None => context.forget_conversation(session_id),
            }
            return;
        }
        other => {
            tracing::debug!("rc ignores {other:?}");
            return;
        }
    };
    // A refused input's answer is ended under its own name.
    let answer_id = match &message {
        SessionCommand::Input(input) => input.answer_id.clone(),
        _ => None,
    };
    if !sessions.contains_key(&session_id) && !room_for_one_more(sessions) {
        tracing::warn!("session {session_id}: refused, {MAX_LIVE_SESSIONS} sessions are open");
        report(
            context,
            session_id,
            answer_id,
            "This computer already has as many conversations open as it takes. Close one, or restart `sven rc`.",
        );
        return;
    }
    let actor = sessions
        .entry(session_id)
        .or_insert_with(|| Mailbox::start(session_id, context));
    actor.activity.touch();
    match actor.commands.try_send(message) {
        Ok(()) => {}
        // Its actor ended (it panicked): this command starts it again.
        Err(mpsc::error::TrySendError::Closed(message)) => {
            tracing::warn!("session {session_id} had stopped; starting it again");
            let actor = Mailbox::start(session_id, context);
            let _ = actor.commands.try_send(message);
            sessions.insert(session_id, actor);
        }
        // It has not taken its last SESSION_QUEUE commands: it is wedged.
        // Waiting on it would hold up every other session's commands, so it
        // is stopped, its conversation told, and its next command starts it
        // again.
        Err(mpsc::error::TrySendError::Full(_)) => {
            if let Some(actor) = sessions.remove(&session_id) {
                actor.task.abort();
            }
            tracing::warn!("session {session_id} stopped taking its commands; stopped it");
            report_stopped(context, session_id, answer_id);
        }
    }
}

/// The most sessions one host runs at once. The server chooses session ids,
/// and each session holds an agent and may start MCP servers, so without a
/// bound a server could open them until the person's machine runs out.
const MAX_LIVE_SESSIONS: usize = 32;

/// Whether one more session may start: after forgetting those whose actor
/// has ended (a closed or finished conversation's), and else releasing the
/// session idle longest. Only when every session is in use (a turn or a
/// background command running) is there none.
fn room_for_one_more(sessions: &mut HashMap<Uuid, Mailbox>) -> bool {
    if sessions.len() >= MAX_LIVE_SESSIONS {
        sessions.retain(|_, actor| !actor.task.is_finished());
    }
    if sessions.len() >= MAX_LIVE_SESSIONS {
        let now = Instant::now();
        let longest = sessions
            .iter()
            .filter_map(|(id, actor)| actor.activity.idle_for(now).map(|idle| (*id, idle)))
            .max_by_key(|(_, idle)| *idle)
            .map(|(id, _)| id);
        if let Some(id) = longest {
            release(sessions, id);
        }
    }
    sessions.len() < MAX_LIVE_SESSIONS
}

/// Ends the waiting answer of a session the router had to stop, without
/// waiting on the uploader: the person sees why, and can send again.
fn report_stopped(context: &SessionContext, session_id: Uuid, answer_id: Option<String>) {
    report(
        context,
        session_id,
        answer_id,
        "This conversation stopped responding and was restarted. Send your last message again.",
    );
}

/// Ends the waiting answer of `session_id` with `message`, without waiting
/// on the uploader.
fn report(context: &SessionContext, session_id: Uuid, answer_id: Option<String>, message: &str) {
    let events = [
        ControlEvent::Session {
            session_id,
            event: AgentEvent::Error(message.into()),
            answer_id: answer_id.clone(),
            part: None,
            offset: None,
        },
        ControlEvent::Session {
            session_id,
            event: AgentEvent::TurnComplete,
            answer_id,
            part: None,
            offset: None,
        },
        ControlEvent::SessionState {
            session_id,
            state: SessionState::Idle,
        },
    ];
    for event in events {
        if context
            .uploads
            .try_send(Upload::Event(Box::new(event)))
            .is_err()
        {
            tracing::warn!("session {session_id}: the uploader is full; its stop is not reported");
            return;
        }
    }
}

/// A session's actor as the router sees it: where its commands go, and its
/// task, to stop it.
struct Mailbox {
    commands: mpsc::Sender<SessionCommand>,
    task: tokio::task::AbortHandle,
    /// Whether its turn runs, and when it was last in use.
    activity: Arc<Activity>,
}

impl Mailbox {
    fn start(session_id: Uuid, context: &Arc<SessionContext>) -> Self {
        let (commands, rx) = mpsc::channel(SESSION_QUEUE);
        let activity = Arc::new(Activity::default());
        let actor = SessionActor::new(session_id, Arc::clone(context), Arc::clone(&activity));
        let task = tokio::spawn(actor.run(rx));
        Self {
            commands,
            task: task.abort_handle(),
            activity,
        }
    }
}

/// Sends the server a page of the catalog of a session here
/// (SL-SPEC-011 section 14.1), and [`ControlEvent::CatalogChanged`] first
/// when the catalog is not the one last sent. Read again each time.
pub(super) fn list_catalog(
    context: &SessionContext,
    request_id: Option<String>,
    query: &str,
    cursor: Option<&str>,
) {
    let (page, changed) = slash::catalog_page(context, request_id, query, cursor);
    let mut events = Vec::new();
    if let Some(generation) = changed {
        events.push(ControlEvent::CatalogChanged { generation });
    }
    events.push(ControlEvent::Catalog(page));
    for event in events {
        // Never waited on: the router calls this, and must not stall on uploads.
        if context
            .uploads
            .try_send(Upload::Event(Box::new(event)))
            .is_err()
        {
            tracing::warn!("the uploader is full or stopped; a catalog page is dropped");
        }
    }
}

/// Tells the server which slash commands a session here can run. The list
/// is read again each time: a command file added since shows up.
pub(super) fn list_slash_commands(context: &SessionContext) {
    let commands = slash::available(&context.working_dir, context.hosted);
    let event = ControlEvent::SlashCommands { commands };
    // Never waited on: the router calls this, and must not stall on uploads.
    if context
        .uploads
        .try_send(Upload::Event(Box::new(event)))
        .is_err()
    {
        tracing::warn!("the uploader is full or stopped; the slash command list is dropped");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::SessionStore;
    use std::time::{Duration, Instant};

    type Uploaded = mpsc::Receiver<Upload>;

    fn test_context() -> (tempfile::TempDir, Arc<SessionContext>, Uploaded) {
        let dir = tempfile::tempdir().unwrap();
        let (uploads, uploaded) = mpsc::channel(64);
        let (asks, asks_open) = mpsc::channel(8);
        std::mem::forget(asks_open);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new({
                let mut config = sven_bootstrap::Config::default();
                config.model.provider = "mock".into();
                config.model.name = "mock-model".into();
                config
            }),
            working_dir: dir.path().to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: crate::ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.path().join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::super::journals::offline(dir.path().join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        (dir, context, uploaded)
    }

    /// The server's limit reaches every session's sub-agent slots: set,
    /// changed and lifted by the latest `set_limits` taken. A host whose
    /// server never sends one (an older server) keeps no limit.
    #[tokio::test]
    async fn the_servers_subagent_limit_applies_to_the_whole_host() {
        let (_dir, context, _uploaded) = test_context();
        assert_eq!(context.subagent_slots.limit(), None);
        let mut sessions = HashMap::new();
        let wire = |json: &str| -> ControlCommand { serde_json::from_str(json).unwrap() };
        route(
            wire(r#"{"type":"set_limits","subagents_max":3}"#),
            &mut sessions,
            &context,
        )
        .await;
        assert_eq!(context.subagent_slots.limit(), Some(3));
        route(wire(r#"{"type":"set_limits"}"#), &mut sessions, &context).await;
        assert_eq!(context.subagent_slots.limit(), None);
        assert!(sessions.is_empty(), "no session is started for it");
    }

    /// The server's document processing budget reaches the host's document
    /// budget, which every session's conversions and workers keep to; a
    /// server before it (N-1) sends only `subagents_max`, and the host keeps
    /// no document budget, as before.
    #[tokio::test]
    async fn the_servers_document_budget_applies_to_the_whole_host() {
        let (_dir, context, _uploaded) = test_context();
        let budget = &context.document_budget;
        assert_eq!(
            (budget.documents_max(), budget.worker_memory_mb()),
            (None, None)
        );
        let mut sessions = HashMap::new();
        let wire = |json: &str| -> ControlCommand { serde_json::from_str(json).unwrap() };
        route(
            wire(r#"{"type":"set_limits","subagents_max":3,"documents_max":2,"document_memory_mb":512}"#),
            &mut sessions,
            &context,
        )
        .await;
        assert_eq!(
            (budget.documents_max(), budget.worker_memory_mb()),
            (Some(2), Some(512))
        );
        route(
            wire(r#"{"type":"set_limits","subagents_max":3}"#),
            &mut sessions,
            &context,
        )
        .await;
        assert_eq!(
            (budget.documents_max(), budget.worker_memory_mb()),
            (None, None)
        );
        assert_eq!(context.subagent_slots.limit(), Some(3));
    }

    /// A workspace read is answered by an uploaded event carrying its id,
    /// without the router waiting on it; an overlong id is not answered.
    #[tokio::test]
    async fn a_workspace_read_is_answered_with_an_uploaded_event() {
        let (dir, context, mut uploaded) = test_context();
        std::fs::write(dir.path().join("a.txt"), "hi").unwrap();
        let mut sessions = HashMap::new();
        let ask = |request_id: String| ControlCommand::ReadWorkspace {
            request_id,
            read: sven_control::WorkspaceRead::File {
                path: "a.txt".into(),
            },
        };
        route(ask("x".repeat(101)), &mut sessions, &context).await;
        route(ask("r1".into()), &mut sessions, &context).await;
        let Some(Upload::Event(event)) = uploaded.recv().await else {
            panic!("an uploaded event")
        };
        assert!(matches!(
            *event,
            ControlEvent::WorkspaceRead {
                ref request_id,
                answer: sven_control::WorkspaceAnswer::File { text: Some(ref t), .. },
            } if request_id == "r1" && t == "hi"
        ));
    }

    /// Terminal commands are handled by the terminals, never waited on: a host
    /// that offers none answers an open with an exit.
    #[tokio::test]
    async fn a_terminal_open_reaches_the_terminals() {
        let (_dir, context, mut uploaded) = test_context();
        let mut sessions = HashMap::new();
        let open = ControlCommand::TerminalOpen {
            terminal_id: "t1".into(),
            cols: 80,
            rows: 24,
        };
        route(open, &mut sessions, &context).await;
        let Some(Upload::Event(event)) = uploaded.recv().await else {
            panic!("an uploaded event")
        };
        assert!(matches!(
            *event,
            ControlEvent::TerminalExited { ref terminal_id, reason: Some(ref r), .. }
                if terminal_id == "t1" && r == "terminals are off on this host"
        ));
    }

    /// A proxy request is handed to the previews, never waited on: a host
    /// that offers none answers it with a reason.
    #[tokio::test]
    async fn a_proxy_http_reaches_the_previews() {
        let (_dir, context, mut uploaded) = test_context();
        let mut sessions = HashMap::new();
        let proxy = ControlCommand::ProxyHttp {
            request_id: "p1".into(),
            port: 5173,
            method: "GET".into(),
            path: "/".into(),
            headers: vec![],
            body: None,
        };
        route(proxy, &mut sessions, &context).await;
        let Some(Upload::Event(event)) = uploaded.recv().await else {
            panic!("an uploaded event")
        };
        assert!(matches!(
            *event,
            ControlEvent::HttpResponse {
                ref request_id,
                outcome: sven_control::HttpOutcome::Failed { ref error },
            } if request_id == "p1" && error == "previews are off on this host"
        ));
    }

    /// What the router hands a session for a `send_input` with these trace
    /// fields: the context its turn will be a child span of, if any.
    async fn trace_routed(
        traceparent: Option<&str>,
        tracestate: Option<&str>,
    ) -> Option<TraceContext> {
        let (_dir, context, _uploaded) = test_context();
        let (mailbox, mut received) = mailbox(false, Duration::ZERO);
        let session_id = Uuid::new_v4();
        let mut sessions = HashMap::from([(session_id, mailbox)]);
        let input = ControlCommand::SendInput {
            invoke: None,
            session_id,
            text: "hello".into(),
            answer_id: Some("a1".into()),
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            author: None,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            traceparent: traceparent.map(str::to_string),
            tracestate: tracestate.map(str::to_string),
        };
        route(input, &mut sessions, &context).await;
        let Ok(SessionCommand::Input(input)) = received.try_recv() else {
            panic!("the input is handed to its session whatever its trace");
        };
        input.trace
    }

    /// Spec: an input's `traceparent` and `tracestate` reach its session as
    /// the context its turn is a child span of; one that is malformed starts
    /// a trace of its own and never refuses the input; one that is absent
    /// leaves the input as it was.
    #[tokio::test]
    async fn an_inputs_trace_context_reaches_its_session_and_a_bad_one_is_dropped() {
        let parent = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";
        let carried = trace_routed(Some(parent), Some("vendor=1"))
            .await
            .expect("a valid context is carried");
        assert_eq!(carried.trace_id(), "0af7651916cd43dd8448eb211c80319c");
        assert_eq!(carried.span_id(), "b7ad6b7169203331");
        assert_eq!(carried.tracestate(), Some("vendor=1"));
        assert_ne!(
            carried.child().span_id(),
            carried.span_id(),
            "the turn's own span is a new one under it"
        );

        assert!(trace_routed(Some("not-a-traceparent"), Some("vendor=1"))
            .await
            .is_none());
        assert!(trace_routed(
            Some("00-00000000000000000000000000000000-b7ad6b7169203331-01"),
            None
        )
        .await
        .is_none());
        assert!(trace_routed(None, Some("vendor=1")).await.is_none());
        assert!(trace_routed(None, None).await.is_none());
    }

    fn live_mailbox() -> Mailbox {
        mailbox(true, Duration::ZERO).0
    }

    /// A session's mailbox whose actor never reads it: working (a turn
    /// running) or not, last active `idle_for` ago; and what it is sent.
    fn mailbox(working: bool, idle_for: Duration) -> (Mailbox, mpsc::Receiver<SessionCommand>) {
        let (commands, receiver) = mpsc::channel(SESSION_QUEUE);
        let activity = Arc::new(Activity::default());
        activity.set_working(working);
        activity.set_last(Instant::now() - idle_for);
        (
            Mailbox {
                commands,
                task: tokio::spawn(std::future::pending::<()>()).abort_handle(),
                activity,
            },
            receiver,
        )
    }

    fn released(receiver: &mut mpsc::Receiver<SessionCommand>) -> bool {
        matches!(receiver.try_recv(), Ok(SessionCommand::Release))
    }

    /// A conversation nobody has written to for RELEASE_AFTER is let go:
    /// its record is kept and its next message opens it again. One whose
    /// turn runs (a tool, an approval waited on) is never let go, however
    /// long it has run.
    #[tokio::test]
    async fn an_idle_session_is_released_and_a_working_one_never_is() {
        let (old_idle, mut old_idle_rx) = mailbox(false, RELEASE_AFTER + Duration::from_secs(60));
        let (old_working, mut old_working_rx) = mailbox(true, RELEASE_AFTER * 6);
        let (recent, mut recent_rx) = mailbox(false, Duration::from_secs(60));
        let ids = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
        let mut sessions =
            HashMap::from([(ids[0], old_idle), (ids[1], old_working), (ids[2], recent)]);
        release_idle(&mut sessions, Instant::now());
        assert!(!sessions.contains_key(&ids[0]) && released(&mut old_idle_rx));
        assert!(sessions.contains_key(&ids[1]) && !released(&mut old_working_rx));
        assert!(sessions.contains_key(&ids[2]) && !released(&mut recent_rx));
    }

    /// A conversation whose background commands still run is in use: the
    /// host goes on watching them (and tells it when one ends) however long
    /// nobody writes to it, so it is never let go while one runs - not when
    /// idle, not when the environment's tools change, not to make room.
    #[tokio::test]
    async fn a_session_whose_background_jobs_run_is_never_released() {
        let (_dir, context, _uploaded) = test_context();
        let (holding, mut holding_rx) = mailbox(false, RELEASE_AFTER * 6);
        holding.activity.set_jobs_running(true);
        let holding_id = Uuid::new_v4();
        let mut sessions = HashMap::from([(holding_id, holding)]);
        release_idle(&mut sessions, Instant::now());
        release_idle_now(&mut sessions);
        assert!(sessions.contains_key(&holding_id) && !released(&mut holding_rx));

        sessions.extend((1..MAX_LIVE_SESSIONS).map(|_| (Uuid::new_v4(), live_mailbox())));
        let next = Uuid::new_v4();
        route(
            ControlCommand::CancelSession {
                session_id: next,
                answer_id: None,
            },
            &mut sessions,
            &context,
        )
        .await;
        assert!(!sessions.contains_key(&next), "no room is made");
        assert!(sessions.contains_key(&holding_id) && !released(&mut holding_rx));

        // Its last job ended: it is idle again, counted from then.
        sessions[&holding_id].activity.set_jobs_running(false);
        let now = Instant::now();
        release_idle(&mut sessions, now);
        assert!(sessions.contains_key(&holding_id) && !released(&mut holding_rx));
        release_idle(&mut sessions, now + RELEASE_AFTER);
        assert!(!sessions.contains_key(&holding_id) && released(&mut holding_rx));
    }

    /// A host full of conversations takes a new one in place of the one
    /// idle longest, never one whose turn runs.
    #[tokio::test]
    async fn a_new_conversation_takes_the_place_of_the_session_idle_longest() {
        let (_dir, context, _uploaded) = test_context();
        let mut sessions: HashMap<Uuid, Mailbox> = (0..MAX_LIVE_SESSIONS - 2)
            .map(|_| (Uuid::new_v4(), live_mailbox()))
            .collect();
        let (longest, mut longest_rx) = mailbox(false, Duration::from_secs(300));
        let (shorter, mut shorter_rx) = mailbox(false, Duration::from_secs(30));
        let (longest_id, shorter_id) = (Uuid::new_v4(), Uuid::new_v4());
        sessions.insert(longest_id, longest);
        sessions.insert(shorter_id, shorter);
        let next = Uuid::new_v4();
        route(
            ControlCommand::CancelSession {
                session_id: next,
                answer_id: None,
            },
            &mut sessions,
            &context,
        )
        .await;
        assert!(sessions.contains_key(&next));
        assert!(!sessions.contains_key(&longest_id) && released(&mut longest_rx));
        assert!(sessions.contains_key(&shorter_id) && !released(&mut shorter_rx));
    }

    /// The server chooses session ids, and each session holds an agent (and
    /// may start MCP servers): a server cannot open more than
    /// [`MAX_LIVE_SESSIONS`] at once on a person's machine. With every one of
    /// them working, one more is refused and its conversation told why; an
    /// ended one frees its place.
    #[tokio::test]
    async fn a_server_cannot_open_sessions_without_end() {
        let (_dir, context, mut uploaded) = test_context();
        let mut sessions: HashMap<Uuid, Mailbox> = (0..MAX_LIVE_SESSIONS)
            .map(|_| (Uuid::new_v4(), live_mailbox()))
            .collect();
        let refused = Uuid::new_v4();
        let open = |id| ControlCommand::CancelSession {
            session_id: id,
            answer_id: None,
        };
        route(open(refused), &mut sessions, &context).await;
        assert_eq!(sessions.len(), MAX_LIVE_SESSIONS);
        assert!(!sessions.contains_key(&refused));
        let mut told = false;
        while let Ok(Upload::Event(event)) = uploaded.try_recv() {
            told |= matches!(*event,
                ControlEvent::Session { session_id, event: AgentEvent::Error(_), .. } if session_id == refused);
        }
        assert!(told, "the refused conversation is told");

        // One ends; the next new session takes its place.
        let ended = *sessions.keys().next().unwrap();
        sessions.get(&ended).unwrap().task.abort();
        tokio::task::yield_now().await;
        let next = Uuid::new_v4();
        route(open(next), &mut sessions, &context).await;
        assert!(sessions.contains_key(&next) && !sessions.contains_key(&ended));
    }

    /// A session that stopped taking its commands holds up nobody else's:
    /// the router never waits on it. It is stopped, and its conversation
    /// told so, and the next command for it starts it again.
    #[tokio::test]
    async fn a_session_that_stopped_taking_commands_holds_up_no_other() {
        let (dir, context, mut uploaded) = test_context();
        let _ = &dir;
        // A session whose actor never reads its mailbox again.
        let wedged = Uuid::new_v4();
        let (commands, _never_read) = mpsc::channel(SESSION_QUEUE);
        let stuck = tokio::spawn(std::future::pending::<()>());
        let mut sessions = HashMap::from([(
            wedged,
            Mailbox {
                commands,
                task: stuck.abort_handle(),
                activity: Arc::default(),
            },
        )]);
        let cancel = |session_id| ControlCommand::CancelSession {
            session_id,
            answer_id: None,
        };
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            for _ in 0..=SESSION_QUEUE {
                route(cancel(wedged), &mut sessions, &context).await;
            }
            route(cancel(Uuid::new_v4()), &mut sessions, &context).await;
        })
        .await
        .expect("the router waited on a session that stopped taking commands");
        assert!(
            stuck.await.unwrap_err().is_cancelled(),
            "the wedged session is stopped"
        );
        assert!(
            !sessions.contains_key(&wedged),
            "its next command starts it again"
        );
        let mut told = Vec::new();
        while let Ok(Upload::Event(event)) = uploaded.try_recv() {
            told.push(*event);
        }
        assert!(
            told.iter().any(|event| matches!(event,
                ControlEvent::Session { session_id, event: AgentEvent::Error(_), .. } if *session_id == wedged)),
            "its conversation is told it stopped: {told:?}"
        );
    }
}
