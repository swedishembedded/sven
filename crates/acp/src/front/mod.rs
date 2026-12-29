// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting every editor drive the
// same running agent as the web and the terminal, for its clients. If your
// team needs expertise in editor and agent integration then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The ACP front of a running `sven rc` host: an editor (or any ACP client)
//! supervises the host and takes part in its conversations, which live at the
//! host's server and are open there at the same time.
//!
//! Unlike `sven acp serve`, which runs sessions of its own, the front runs
//! none: every session is the host's, started and answered as the server's
//! are. The client lists, starts and loads conversations, sends messages
//! (posted to the server, which orders them with messages from anywhere
//! else), sees every turn of an open conversation whoever started it, and
//! decides waiting calls (relayed through the server, so every place shows
//! the decision).
//!
//! sven's own extensions, all optional for a client:
//!
//! * `initialize` `_meta` [`SVEN_EVENTS_META_KEY`]`: true`: the client draws
//!   sven's events itself; they then come whole as [`SESSION_EVENT_METHOD`]
//!   instead of as ACP updates.
//! * [`MODELS_METHOD`] (request): the server's model catalogue, as its own
//!   interface presents it.
//! * [`ATTACH_CHOICES_METHOD`], [`ATTACH_CONTENT_METHOD`] (requests): what
//!   can be attached from the server, and an item's content (`attach_items`).
//! * `sven/cancel_tool` (notification): stop one call.
//! * Notifications to the client: [`HISTORY_METHOD`] (a loaded
//!   conversation's messages, whole), [`USER_MESSAGE_METHOD`],
//!   [`PERMISSION_RESOLVED_METHOD`], [`SESSIONS_CHANGED_METHOD`],
//!   [`HOST_EVENT_METHOD`], [`RESYNC_METHOD`].
//! * A conversation's loop and journal (`loops`): [`LOOP_COMMAND_METHOD`],
//!   [`LOOP_PLAN_VIEW_METHOD`], [`JOURNAL_READ_METHOD`],
//!   [`JOURNAL_ENTRY_METHOD`], and the notification
//!   [`JOURNAL_APPENDED_METHOD`].

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use agent_client_protocol::{
    AgentSideConnection, AvailableCommand, AvailableCommandsUpdate, Client, ContentBlock,
    ContentChunk, ExtNotification, PermissionOption, PermissionOptionKind,
    RequestPermissionOutcome, RequestPermissionRequest, SelectedPermissionOutcome,
    SessionNotification, SessionUpdate, ToolCallUpdate, ToolCallUpdateFields,
};
use sven_control::ControlEvent;
use sven_remote::{HostLink, Observed};
use sven_vocab::SessionEvent;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use uuid::Uuid;

mod agent;
mod archive;
mod attach_items;
mod attachments;
mod history;
mod loops;
mod manage;
mod refusal;
mod signin;
mod voice;
mod watch;

pub use archive::{ARCHIVE_META_KEY, ARCHIVE_METHOD, UNARCHIVE_METHOD};
pub use loops::{
    JOURNAL_APPENDED_METHOD, JOURNAL_ENTRY_METHOD, JOURNAL_READ_METHOD, LOOP_COMMAND_METHOD,
    LOOP_PLAN_VIEW_METHOD,
};
pub use manage::{
    COST_METHOD, DELETE_METHOD, EDIT_METHOD, FILE_METHOD, REGENERATE_METHOD, UPDATE_METHOD,
};
pub use refusal::SERVER_REFUSED_CODE;
pub use signin::{
    HostProgress, SignIn, StartHost, StoreLogin, AUTH_CODE_METHOD, AUTH_MESSAGE_METHOD,
    AUTH_OPEN_METHOD, SIGN_IN_METHOD,
};
pub use voice::{VOICE_CANCEL_METHOD, VOICE_EVENT_METHOD, VOICE_START_METHOD, VOICE_STOP_METHOD};

use agent::{HostFront, Shared};
use watch::{Ending, Out, Watch};

/// The `initialize` `_meta` key with which a client asks for sven's events
/// whole.
pub const SVEN_EVENTS_META_KEY: &str = "sven.events";
/// Request: the server's model catalogue.
pub const MODELS_METHOD: &str = "sven/models";
/// Request: a person's answer to a question the agent asked (the `Question`
/// session event): `{sessionId, id, answer}`. The first answer from
/// anywhere is the one.
pub const ANSWER_QUESTION_METHOD: &str = "sven/question/answer";
/// Request: stop the host (it detaches from its server), for every client.
pub const HOST_STOP_METHOD: &str = "sven/host/stop";
/// Request: lend the host's sessions this client's tools while it is
/// connected (`{name, server, preload}`; `server` absent withdraws them).
pub const ENVIRONMENT_TOOLS_METHOD: &str = "sven/environment/tools";
/// Request: what can be attached from the signed-in server for a text
/// (`{q}`, answered `{choices, knowledgeAway}`; SL-SPEC-012 ATT-6).
pub const ATTACH_CHOICES_METHOD: &str = "sven/attach/choices";
/// Request: the content of an item of the server (`{reference}`, answered
/// `{name, data}`, the bytes in base64).
pub const ATTACH_CONTENT_METHOD: &str = "sven/attach/content";
/// Request: steer the turn running in a session (`{sessionId, text}`,
/// answered `{}`): the server hands the text to the turn, which takes it at
/// its next safe point and records it as the person's message. An error when
/// no turn this client started runs there.
pub const STEER_METHOD: &str = "sven/conversation/steer";
/// The `initialize` `_meta` key listing the extension methods this front
/// answers, by their wire names (with ACP's leading `_`).
pub const EXTENSIONS_META_KEY: &str = "sven.extensions";
/// What [`EXTENSIONS_META_KEY`] lists: only methods whose answer the front
/// can back. Capabilities, requirements and specifications wait for a
/// service read the front can relay. A client that sees the loop and
/// journal methods is also told [`JOURNAL_APPENDED_METHOD`].
pub const ADVERTISED_EXTENSIONS: [&str; 9] = [
    "_sven/conversation/steer",
    "_sven/conversation/archive",
    "_sven/conversation/unarchive",
    "_sven/attach/choices",
    "_sven/attach/content",
    "_sven/loop/command",
    "_sven/loop/plan_view",
    "_sven/journal/read",
    "_sven/journal/entry",
];
/// The `initialize` `_meta` key listing the host capabilities a client may
/// gate its controls on (PRO-5a): the same names the wire's capability
/// header carries.
pub const CAPABILITIES_META_KEY: &str = "sven.capabilities";
/// What [`CAPABILITIES_META_KEY`] lists: the capabilities of the loop
/// requests this front relays.
pub const ADVERTISED_CAPABILITIES: [&str; 1] =
    [sven_control::loops::CONVERSATION_LOOPS_CAPABILITY];
/// Request: answer a session's next messages with this model
/// (`{sessionId, model}`); the server keeps it as the conversation's model.
pub const SET_MODEL_METHOD: &str = "sven/set_model";
/// Notification: one of a session's events, whole.
pub const SESSION_EVENT_METHOD: &str = "sven/session_event";
/// Notification: a loaded conversation's messages, whole.
pub const HISTORY_METHOD: &str = "sven/history";
/// Notification: the person's message of a turn started elsewhere.
pub const USER_MESSAGE_METHOD: &str = "sven/user_message";
/// Notification: a call put to the client was decided (here or elsewhere).
pub const PERMISSION_RESOLVED_METHOD: &str = "sven/permission_resolved";
/// Notification: a conversation the client has not opened appeared.
pub const SESSIONS_CHANGED_METHOD: &str = "sven/sessions_changed";
/// Notification: the host's other news (goals, slash commands, call
/// descriptions, background jobs), whole.
pub const HOST_EVENT_METHOD: &str = "sven/host_event";
/// Notification: the host's state changed (`sven.host` of `initialize`).
pub const STATUS_METHOD: &str = "sven/status";
/// Notification: the client fell behind and missed events; it reloads what
/// it shows.
pub const RESYNC_METHOD: &str = "sven/resync";

/// What goes to the client.
pub(crate) enum ToClient {
    Update(SessionNotification),
    Ext(ExtNotification),
    Ask {
        session: Uuid,
        call_id: String,
        request: RequestPermissionRequest,
    },
    /// Answered once everything queued before it has been written, so a
    /// response sent after it never overtakes the events it concludes.
    Flush(tokio::sync::oneshot::Sender<()>),
    /// A request to the client, answered to `reply`.
    Request {
        method: &'static str,
        params: serde_json::Value,
        reply: tokio::sync::oneshot::Sender<anyhow::Result<serde_json::Value>>,
    },
}

/// The state a client without a host is told: a shared host connecting to
/// its server, one that did not start (and why), or signed out.
pub(crate) fn pending_status(progress: Option<&HostProgress>) -> serde_json::Value {
    match progress {
        Some(HostProgress::Starting) => serde_json::json!({ "state": "connecting" }),
        Some(HostProgress::Failed(message)) => {
            serde_json::json!({ "state": "failed", "message": message })
        }
        Some(HostProgress::Started(link)) => host_status(Some(link.as_ref())),
        Some(HostProgress::Refused(reason)) => refused_status(reason),
        Some(HostProgress::Idle) | None => host_status(None),
    }
}

/// Signed out, because the server refused the saved sign-in.
fn refused_status(reason: &str) -> serde_json::Value {
    serde_json::json!({ "state": "signed_out", "reason": reason })
}

/// Follows a shared host that is still starting for a client without one:
/// the client joins it once it runs, or is told why it did not start.
fn follow_start(
    mut progress: tokio::sync::watch::Receiver<HostProgress>,
    host: Rc<RefCell<Option<HostLink>>>,
    shared: Rc<RefCell<Shared>>,
    to_client: mpsc::UnboundedSender<ToClient>,
) {
    tokio::task::spawn_local(async move {
        loop {
            let now = progress.borrow_and_update().clone();
            match now {
                HostProgress::Started(link) => {
                    // A client that signed in meanwhile has its host already.
                    if host.borrow().is_none() {
                        *host.borrow_mut() = Some((*link).clone());
                        watch_host(*link, shared, to_client);
                    }
                    return;
                }
                HostProgress::Refused(reason) => {
                    let _ =
                        to_client.send(ToClient::Ext(ext(STATUS_METHOD, &refused_status(&reason))));
                    return;
                }
                HostProgress::Failed(message) => {
                    let _ = to_client.send(ToClient::Ext(ext(
                        STATUS_METHOD,
                        &serde_json::json!({ "state": "failed", "message": message }),
                    )));
                    return;
                }
                HostProgress::Idle | HostProgress::Starting => {}
            }
            if progress.changed().await.is_err() {
                return;
            }
        }
    });
}

/// The host's state as a client sees it: signed out, or who and where.
pub(crate) fn host_status(link: Option<&HostLink>) -> serde_json::Value {
    match link {
        None => serde_json::json!({ "state": "signed_out" }),
        Some(link) => {
            let identity = link.identity();
            serde_json::json!({
                "state": "connected",
                "server": identity.server,
                "name": identity.workspace_name,
                "account": identity.account,
                "environment": identity.environment_id,
                "workingDir": identity.working_dir,
            })
        }
    }
}

/// Tells the client everything the host behind `link` handles from now on.
pub(crate) fn watch_host(
    link: HostLink,
    shared: Rc<RefCell<Shared>>,
    to_client: mpsc::UnboundedSender<ToClient>,
) {
    let _ = to_client.send(ToClient::Ext(ext(STATUS_METHOD, &host_status(Some(&link)))));
    let mut observed = link.observe();
    let (follow, follows) = mpsc::unbounded_channel();
    loops::follow_journals(link.clone(), follows, to_client.clone());
    shared.borrow_mut().follow = Some(follow.clone());
    tokio::task::spawn_local(async move {
        // The host's slash commands, for the client to offer before any
        // conversation is open (asked once subscribed, so the answer is seen).
        let _ = link
            .send(sven_control::ControlCommand::ListSlashCommands)
            .await;
        // And its catalog, which a full client draws (SL-SPEC-011 SUR-2):
        // the host is this binary's own, so it takes the request.
        let _ = link.send(catalog_request(None)).await;
        loop {
            let item = match observed.recv().await {
                Ok(item) => item,
                Err(RecvError::Lagged(missed)) => {
                    let _ = follow.send(loops::Follow::All);
                    let _ = to_client.send(ToClient::Ext(ext(
                        RESYNC_METHOD,
                        &serde_json::json!({"missed": missed}),
                    )));
                    continue;
                }
                Err(RecvError::Closed) => break,
            };
            if let Observed::Journal { session_id } = item {
                let _ = follow.send(loops::Follow::Due(session_id));
                continue;
            }
            // The rest of a catalog, a page at a time; a changed one again.
            match &item {
                Observed::Event(ControlEvent::Catalog(page)) => {
                    if let Some(cursor) = &page.next_cursor {
                        let _ = link.send(catalog_request(Some(cursor.clone()))).await;
                    }
                }
                Observed::Event(ControlEvent::CatalogChanged { .. }) => {
                    let _ = link.send(catalog_request(None)).await;
                }
                _ => {}
            }
            let ended = ending_of(&item);
            let outs = shared.borrow_mut().watch.observe(item);
            for out in outs {
                relay(&shared, &to_client, out);
            }
            if let Some((answer, ending)) = ended {
                if let Some(waiter) = shared.borrow_mut().waiters.remove(&answer) {
                    let _ = waiter.send(ending);
                }
            }
        }
        let _ = to_client.send(ToClient::Ext(ext(
            STATUS_METHOD,
            &serde_json::json!({ "state": "stopped" }),
        )));
    });
}

/// A request for a page of the host's catalog, from `cursor`.
fn catalog_request(cursor: Option<String>) -> sven_control::ControlCommand {
    sven_control::ControlCommand::ListCatalog {
        request_id: format!("acp-front-{}", Uuid::new_v4()),
        query: String::new(),
        cursor,
    }
}

pub(crate) fn ext(method: &str, params: &serde_json::Value) -> ExtNotification {
    let raw = serde_json::value::to_raw_value(params)
        .unwrap_or_else(|_| serde_json::value::RawValue::from_string("null".into()).unwrap());
    ExtNotification::new(method, Arc::from(raw))
}

/// Tells the client `out`, in the form it asked for.
pub(crate) fn relay(
    shared: &Rc<RefCell<Shared>>,
    to_client: &mpsc::UnboundedSender<ToClient>,
    out: Out,
) {
    let full = shared.borrow().full_events;
    let message = match out {
        Out::UserMessage {
            session,
            text,
            answer,
        } => {
            if full {
                ToClient::Ext(ext(
                    USER_MESSAGE_METHOD,
                    &serde_json::json!({"sessionId": session, "text": text, "answerId": answer}),
                ))
            } else {
                ToClient::Update(SessionNotification::new(
                    session.to_string(),
                    SessionUpdate::UserMessageChunk(ContentChunk::new(ContentBlock::from(text))),
                ))
            }
        }
        Out::Event {
            session,
            event,
            answer,
        } => {
            if full {
                ToClient::Ext(ext(
                    SESSION_EVENT_METHOD,
                    &serde_json::json!({"sessionId": session, "answerId": answer, "event": event}),
                ))
            } else {
                let Some(update) = crate::bridge::agent_event_to_session_update(&event) else {
                    return;
                };
                ToClient::Update(SessionNotification::new(session.to_string(), update))
            }
        }
        Out::Ask {
            session,
            call_id,
            tool_name,
            args,
        } => ToClient::Ask {
            session,
            request: permission_request(session, &call_id, &tool_name, args),
            call_id,
        },
        Out::Decided { session, call_id } => ToClient::Ext(ext(
            PERMISSION_RESOLVED_METHOD,
            &serde_json::json!({"sessionId": session, "toolCallId": call_id}),
        )),
        Out::SessionsChanged => ToClient::Ext(ext(SESSIONS_CHANGED_METHOD, &serde_json::json!({}))),
        Out::Other { session, event } => {
            if !full {
                // A client of plain ACP learns the commands it may offer.
                if let ControlEvent::SlashCommands { commands } = &event {
                    let offered: Vec<_> = commands
                        .iter()
                        .map(|c| AvailableCommand::new(c.name.clone(), c.description.clone()))
                        .collect();
                    for open in shared.borrow().watch.open_sessions() {
                        let _ = to_client.send(ToClient::Update(SessionNotification::new(
                            open.to_string(),
                            SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(
                                offered.clone(),
                            )),
                        )));
                    }
                }
                return;
            }
            ToClient::Ext(ext(
                HOST_EVENT_METHOD,
                &serde_json::json!({"sessionId": session, "event": event}),
            ))
        }
    };
    let _ = to_client.send(message);
}

fn permission_request(
    session: Uuid,
    call_id: &str,
    tool_name: &str,
    args: serde_json::Value,
) -> RequestPermissionRequest {
    let call = ToolCallUpdate::new(
        call_id.to_string(),
        ToolCallUpdateFields::new()
            .title(tool_name.to_string())
            .raw_input(args),
    );
    RequestPermissionRequest::new(
        session.to_string(),
        call,
        vec![
            PermissionOption::new("allow_once", "Allow once", PermissionOptionKind::AllowOnce),
            PermissionOption::new("reject_once", "Reject", PermissionOptionKind::RejectOnce),
        ],
    )
}

/// The turn `observed` ends, and how.
fn ending_of(observed: &Observed) -> Option<(String, Ending)> {
    let Observed::Event(ControlEvent::Session {
        event, answer_id, ..
    }) = observed
    else {
        return None;
    };
    let ending = match event {
        SessionEvent::TurnComplete => Ending::Complete,
        SessionEvent::Aborted { .. } => Ending::Cancelled,
        _ => return None,
    };
    Some((answer_id.clone()?, ending))
}

/// [`serve_host_front`] on this process's standard input and output.
///
/// # Errors
///
/// The connection fails.
pub async fn serve_host_front_stdio(
    link: Option<HostLink>,
    sign_in: Option<SignIn>,
) -> anyhow::Result<()> {
    serve_host_front_io(link, sign_in, tokio::io::stdin(), tokio::io::stdout()).await
}

/// [`serve_host_front`] on a tokio stream: a local socket, a pipe.
///
/// # Errors
///
/// The connection fails.
pub async fn serve_host_front_io<R, W>(
    link: Option<HostLink>,
    sign_in: Option<SignIn>,
    incoming: R,
    outgoing: W,
) -> anyhow::Result<()>
where
    R: tokio::io::AsyncRead + Unpin + 'static,
    W: tokio::io::AsyncWrite + Unpin + 'static,
{
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};
    serve_host_front(link, sign_in, incoming.compat(), outgoing.compat_write()).await
}

/// Serves the ACP front of the host behind `link` over `incoming` and
/// `outgoing` until the client disconnects. The host keeps running. Without
/// a host yet (sven is not signed in), the client signs in with
/// `authenticate`, which `sign_in` runs and which starts the host.
///
/// # Errors
///
/// The connection fails.
pub async fn serve_host_front<R, W>(
    link: Option<HostLink>,
    sign_in: Option<SignIn>,
    incoming: R,
    outgoing: W,
) -> anyhow::Result<()>
where
    R: futures::AsyncRead + Unpin + 'static,
    W: futures::AsyncWrite + Unpin + 'static,
{
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async move {
            let shared = Rc::new(RefCell::new(Shared {
                watch: Watch::default(),
                waiters: std::collections::HashMap::new(),
                running: std::collections::HashMap::new(),
                models: std::collections::HashMap::new(),
                dictation: voice::Dictation::default(),
                lent: Vec::new(),
                full_events: false,
                follow: None,
                attach: None,
            }));
            let (to_client, mut to_client_rx) = mpsc::unbounded_channel::<ToClient>();
            let host = Rc::new(RefCell::new(link.clone()));
            let starting = sign_in.as_ref().and_then(|s| s.progress.clone());
            let front = HostFront::new(
                Rc::clone(&host),
                sign_in,
                Rc::clone(&shared),
                to_client.clone(),
            );
            let (conn, handle_io) =
                AgentSideConnection::new(front, outgoing, incoming, |fut| {
                    tokio::task::spawn_local(fut);
                });
            let conn = Rc::new(conn);
            if let Some(link) = link {
                watch_host(link, Rc::clone(&shared), to_client.clone());
            } else if let Some(progress) = starting {
                follow_start(progress, Rc::clone(&host), Rc::clone(&shared), to_client.clone());
            }

            // What goes to the client, in order; a permission question waits
            // for its answer apart, and the answer goes to the server.
            {
                let conn = Rc::clone(&conn);
                let host = Rc::clone(&host);
                tokio::task::spawn_local(async move {
                    while let Some(message) = to_client_rx.recv().await {
                        match message {
                            ToClient::Update(update) => {
                                let _ = conn.session_notification(update).await;
                            }
                            ToClient::Ext(note) => {
                                let _ = conn.ext_notification(note).await;
                            }
                            ToClient::Flush(done) => {
                                let _ = done.send(());
                            }
                            ToClient::Request {
                                method,
                                params,
                                reply,
                            } => {
                                let conn = Rc::clone(&conn);
                                tokio::task::spawn_local(async move {
                                    let raw = serde_json::value::to_raw_value(&params)
                                        .map_err(anyhow::Error::from);
                                    let answer = match raw {
                                        Ok(raw) => conn
                                            .ext_method(agent_client_protocol::ExtRequest::new(
                                                method,
                                                Arc::from(raw),
                                            ))
                                            .await
                                            .map_err(|e| anyhow::anyhow!("{e}"))
                                            .and_then(|r| {
                                                serde_json::from_str(r.0.get())
                                                    .map_err(anyhow::Error::from)
                                            }),
                                        Err(e) => Err(e),
                                    };
                                    let _ = reply.send(answer);
                                });
                            }
                            ToClient::Ask {
                                session,
                                call_id,
                                request,
                            } => {
                                let conn = Rc::clone(&conn);
                                let Some(link) = host.borrow().clone() else {
                                    continue;
                                };
                                tokio::task::spawn_local(async move {
                                    let approve = matches!(
                                        conn.request_permission(request).await.map(|r| r.outcome),
                                        Ok(RequestPermissionOutcome::Selected(
                                            SelectedPermissionOutcome { ref option_id, .. }
                                        )) if &*option_id.0 == "allow_once"
                                    );
                                    if let Err(e) = link
                                        .server()
                                        .decide_approval(session, &call_id, approve)
                                        .await
                                    {
                                        tracing::warn!(
                                            "call {call_id}: the decision did not reach the server: {e:#}"
                                        );
                                    }
                                });
                            }
                        }
                    }
                });
            }

            let ended = handle_io
                .await
                .map_err(|e| anyhow::anyhow!("ACP I/O error: {e}"));
            // The client is gone, and the tools it lent with it.
            let lent = std::mem::take(&mut shared.borrow_mut().lent);
            if let Some(link) = host.borrow().clone() {
                for name in lent {
                    link.set_environment_tools(&name, None);
                }
            }
            ended
        })
        .await
}
