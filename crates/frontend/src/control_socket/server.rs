// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The session's side of the local control socket.

use std::os::unix::fs::{FileTypeExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::Context as _;
use sven_control::{ControlCommand, ControlEvent, SessionInfo, SessionState};
use sven_model::Message;
use sven_session_model::reduce_history;
use sven_vocab::SessionEvent;
use tokio::io::{AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{broadcast, mpsc, Semaphore};
use uuid::Uuid;

use super::{
    history_entries, read_line, to_line, ServedSession, BUSY, CONFLICT, NOT_FOUND, REFUSED,
};

/// Messages taken from clients and not yet taken by the session.
const INBOX: usize = 64;
/// Events a slow client may fall behind by before it is told it lost some.
const EVENTS: usize = 1024;
/// Clients connected at once; one more is closed at once.
const CONNECTIONS: usize = 32;
/// Unix socket paths are short (104 bytes on macOS, 108 on Linux).
const MAX_PATH: usize = 100;

/// A person's message, taken from a client of the socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intervention {
    pub text: String,
    /// Sent to steer the turn running (`send_input`'s `steer`).
    pub steer: bool,
    /// When the socket took it.
    pub sent_at: chrono::DateTime<chrono::Utc>,
}

/// A session's control socket: it takes clients until it is dropped, sends
/// them what [`Self::publish`] is given and hands their messages to
/// [`Self::recv`].
///
/// The socket file is removed when the server is dropped, and when the
/// process exits without dropping it (`std::process::exit`).
pub struct ControlServer {
    shared: Arc<Shared>,
    inbox: mpsc::Receiver<Intervention>,
    accept: tokio::task::JoinHandle<()>,
    path: PathBuf,
}

struct Shared {
    info: SessionInfo,
    events: broadcast::Sender<Arc<str>>,
    inbox: mpsc::Sender<Intervention>,
    served: Mutex<Served>,
}

/// What the socket knows of the session; publishing and attaching take it
/// in turn, so a client's history and the events after it neither miss nor
/// repeat one.
struct Served {
    state: SessionState,
    history: Vec<Message>,
    /// The session still takes messages.
    open: bool,
    /// Numbers each published event with its reply and offset
    /// (`stream-identity`, ADR 0011).
    parts: sven_interaction::PartTracker,
}

impl ControlServer {
    /// Listens at `path` for `session`. The socket is created `0600`; a
    /// stale socket at `path` (nothing answers it) is replaced, while one a
    /// running session answers, or any other file, is left alone and
    /// refused. Must be called within a Tokio runtime.
    ///
    /// # Errors
    ///
    /// The path is too long for a socket, taken, or cannot be bound.
    pub fn bind(path: &Path, session: ServedSession) -> anyhow::Result<Self> {
        anyhow::ensure!(
            path.as_os_str().len() < MAX_PATH,
            "the control socket path {} is too long (a socket path has fewer than {MAX_PATH} bytes)",
            path.display()
        );
        clear_stale(path)?;
        let listener = bind_private(path)?;
        exit_cleanup::register(path);
        let (inbox_tx, inbox) = mpsc::channel(INBOX);
        let shared = Arc::new(Shared {
            info: SessionInfo {
                id: session.id,
                mode: session.mode,
                state: SessionState::Idle,
                working_dir: session.working_dir,
                created_at: chrono::Utc::now().to_rfc3339(),
            },
            events: broadcast::channel(EVENTS).0,
            inbox: inbox_tx,
            served: Mutex::new(Served {
                state: SessionState::Idle,
                history: Vec::new(),
                open: true,
                parts: sven_interaction::PartTracker::default(),
            }),
        });
        let accept = tokio::spawn(accept_loop(listener, Arc::clone(&shared)));
        Ok(Self {
            shared,
            inbox,
            accept,
            path: path.to_path_buf(),
        })
    }

    /// Where the socket listens.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The next message a client sent. Cancel-safe.
    pub async fn recv(&mut self) -> Option<Intervention> {
        self.inbox.recv().await
    }

    /// A message a client sent, if one waits.
    pub fn try_recv(&mut self) -> Option<Intervention> {
        self.inbox.try_recv().ok()
    }

    /// Sends `event` of the session to every attached client and adds what
    /// it says to the history an attaching client is given. A turn's end
    /// makes the session idle.
    pub fn publish(&self, event: &SessionEvent) {
        let mut served = self.shared.served();
        reduce_history(event, &mut served.history);
        let (part, offset) = served.parts.place(None, event);
        self.shared.send(&ControlEvent::Session {
            session_id: self.shared.info.id,
            event: event.clone(),
            answer_id: None,
            part,
            offset,
        });
        if matches!(
            event,
            SessionEvent::TurnComplete | SessionEvent::Aborted { .. }
        ) {
            self.shared.set_state(&mut served, SessionState::Idle);
        }
    }

    /// A turn starts on the person's message `text` (the session's own
    /// prompt, or a message a client sent): shown to every client as a
    /// `UserMessage` and kept in the history.
    pub fn turn_started(&self, text: &str) {
        let mut served = self.shared.served();
        served.history.push(Message::user(text));
        self.shared.send(&ControlEvent::Session {
            session_id: self.shared.info.id,
            event: SessionEvent::UserMessage(text.to_string()),
            answer_id: None,
            part: None,
            offset: None,
        });
        self.shared.set_state(&mut served, SessionState::Running);
    }

    /// Ends the session's input when no message waits: from then on a
    /// message is refused, and clients are told the session completed.
    /// `false`, and nothing changes, when a message waits to be taken.
    pub fn close_if_idle(&mut self) -> bool {
        let mut served = self.shared.served();
        if !self.inbox.is_empty() {
            return false;
        }
        served.open = false;
        self.shared.set_state(&mut served, SessionState::Completed);
        true
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.accept.abort();
        exit_cleanup::unregister(&self.path);
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Shared {
    fn served(&self) -> MutexGuard<'_, Served> {
        self.served.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, event: &ControlEvent) {
        // No receiver is no client; nothing to tell.
        let _ = self.events.send(Arc::from(to_line(event)));
    }

    fn set_state(&self, served: &mut Served, state: SessionState) {
        if served.state != state {
            served.state = state.clone();
            self.send(&ControlEvent::SessionState {
                session_id: self.info.id,
                state,
            });
        }
    }

    /// The session as the first line of every connection names it.
    fn hello(&self) -> String {
        let mut info = self.info.clone();
        info.state = self.served().state.clone();
        to_line(&ControlEvent::SessionList {
            sessions: vec![info],
        })
    }

    /// Answers `command` of one connection: the lines to send it, and
    /// whether it now follows the session's events (`Some(None)` stops).
    fn handle(&self, command: ControlCommand) -> Answer {
        match command {
            ControlCommand::ListSessions => Answer::lines(vec![self.hello()]),
            ControlCommand::Attach { session_id } | ControlCommand::Subscribe { session_id }
                if session_id != self.info.id =>
            {
                Answer::refused(NOT_FOUND, not_served(session_id))
            }
            ControlCommand::Attach { .. } => {
                let served = self.served();
                let history = to_line(&ControlEvent::History {
                    session_id: self.info.id,
                    entries: history_entries(&served.history),
                });
                Answer {
                    lines: vec![history],
                    follow: Some(Some(self.events.subscribe())),
                }
            }
            ControlCommand::Subscribe { .. } => {
                let _served = self.served();
                Answer {
                    lines: Vec::new(),
                    follow: Some(Some(self.events.subscribe())),
                }
            }
            ControlCommand::Unsubscribe { .. } => Answer {
                lines: Vec::new(),
                follow: Some(None),
            },
            ControlCommand::SendInput {
                invoke: _,
                session_id,
                text,
                answer_id: _,
                attachments,
                steer,
                ask_every_tool,
                author: _,
                ocr_model,
                mentioned_connectors,
                traceparent: _,
                tracestate: _,
            } => {
                if session_id != self.info.id {
                    return Answer::refused(NOT_FOUND, not_served(session_id));
                }
                if !attachments.is_empty()
                    || ask_every_tool
                    || ocr_model.is_some()
                    || !mentioned_connectors.is_empty()
                {
                    return Answer::refused(
                        REFUSED,
                        "a local control socket takes a message's text and steer, nothing else"
                            .into(),
                    );
                }
                if text.trim().is_empty() {
                    return Answer::refused(REFUSED, "the message is empty".into());
                }
                self.take(text, steer)
            }
            other => Answer::refused(
                REFUSED,
                format!(
                    "{} is not offered on a local control socket",
                    command_name(&other)
                ),
            ),
        }
    }

    /// Takes a person's message for the session, or says why not.
    fn take(&self, text: String, steer: bool) -> Answer {
        let served = self.served();
        if !served.open {
            return Answer::refused(
                CONFLICT,
                "the session has ended; the message was not delivered".into(),
            );
        }
        if served.state == SessionState::Running && !steer {
            return Answer::refused(
                CONFLICT,
                "a turn is running; send the message with steer to steer it".into(),
            );
        }
        let intervention = Intervention {
            text,
            steer,
            sent_at: chrono::Utc::now(),
        };
        match self.inbox.try_send(intervention) {
            Ok(()) => Answer::lines(Vec::new()),
            Err(mpsc::error::TrySendError::Full(_)) => Answer::refused(
                BUSY,
                "too many messages are waiting; send it again shortly".into(),
            ),
            Err(mpsc::error::TrySendError::Closed(_)) => Answer::refused(
                CONFLICT,
                "the session has ended; the message was not delivered".into(),
            ),
        }
    }
}

/// What a connection does with a command.
struct Answer {
    lines: Vec<String>,
    /// `Some(Some(_))`: follow the session's events from here; `Some(None)`:
    /// stop following; `None`: as it was.
    follow: Option<Option<broadcast::Receiver<Arc<str>>>>,
}

impl Answer {
    fn lines(lines: Vec<String>) -> Self {
        Self {
            lines,
            follow: None,
        }
    }

    fn refused(code: u32, message: String) -> Self {
        Self::lines(vec![to_line(&ControlEvent::NodeError { code, message })])
    }
}

fn not_served(session_id: Uuid) -> String {
    format!("this socket does not serve session {session_id}")
}

/// The wire name of `command` (its `type`).
fn command_name(command: &ControlCommand) -> String {
    serde_json::to_value(command)
        .ok()
        .and_then(|value| value.get("type")?.as_str().map(str::to_string))
        .unwrap_or_else(|| "this command".into())
}

/// Removes a socket nothing answers at `path`; refuses a live one and any
/// other kind of file.
fn clear_stale(path: &Path) -> anyhow::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
        Ok(meta) if meta.file_type().is_socket() => {
            anyhow::ensure!(
                std::os::unix::net::UnixStream::connect(path).is_err(),
                "{} is the control socket of a running session",
                path.display()
            );
            std::fs::remove_file(path).with_context(|| path.display().to_string())
        }
        Ok(_) => anyhow::bail!("{} exists and is not a socket", path.display()),
    }
}

/// Binds a socket at `path` that only its owner may connect to: bound under
/// a name of its own beside `path`, made `0600`, then renamed into place,
/// so `path` is never a socket with wider permissions.
fn bind_private(path: &Path) -> anyhow::Result<UnixListener> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let staging = dir.join(format!(".sven-control-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&staging);
    let bound = (|| {
        let listener = std::os::unix::net::UnixListener::bind(&staging)?;
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&staging, path)?;
        listener.set_nonblocking(true)?;
        UnixListener::from_std(listener)
    })();
    if bound.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    bound.with_context(|| format!("binding the control socket {}", path.display()))
}

async fn accept_loop(listener: UnixListener, shared: Arc<Shared>) {
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                tracing::warn!("control socket: accept failed: {e}");
                // Out of descriptors, say: let some close before trying again.
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        if !same_user(&stream) {
            continue;
        }
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            continue;
        };
        let shared = Arc::clone(&shared);
        tokio::spawn(async move {
            serve(stream, shared).await;
            drop(slot);
        });
    }
}

/// The peer runs as the user this session runs as.
fn same_user(stream: &UnixStream) -> bool {
    // SAFETY: geteuid cannot fail and touches no memory.
    let uid = unsafe { libc::geteuid() };
    stream.peer_cred().is_ok_and(|peer| peer.uid() == uid)
}

/// One client: the session's first line, then its commands answered and,
/// once it attached, the session's events, until either side closes.
async fn serve(stream: UnixStream, shared: Arc<Shared>) {
    let (read, mut write) = stream.into_split();
    // Lines are read on a task of their own, so a line half read is never
    // lost to an event sent in between.
    let (lines_tx, mut lines) = mpsc::channel(16);
    let reader = tokio::spawn(async move {
        let mut read = BufReader::new(read);
        loop {
            let line = read_line(&mut read).await;
            let last = !matches!(line, Ok(Some(_)));
            if lines_tx.send(line).await.is_err() || last {
                return;
            }
        }
    });
    let mut events: Option<broadcast::Receiver<Arc<str>>> = None;
    if write.write_all(shared.hello().as_bytes()).await.is_err() {
        reader.abort();
        return;
    }
    loop {
        let out = tokio::select! {
            line = lines.recv() => match line {
                Some(Ok(Some(line))) if line.trim().is_empty() => continue,
                Some(Ok(Some(line))) => match serde_json::from_str::<ControlCommand>(&line) {
                    Ok(command) => {
                        let answer = shared.handle(command);
                        if let Some(follow) = answer.follow {
                            events = follow;
                        }
                        answer.lines
                    }
                    Err(e) => {
                        let refusal = to_line(&ControlEvent::NodeError {
                            code: REFUSED,
                            message: format!("not a control command: {e}"),
                        });
                        let _ = write.write_all(refusal.as_bytes()).await;
                        break;
                    }
                },
                Some(Err(e)) => {
                    let refusal = to_line(&ControlEvent::NodeError {
                        code: REFUSED,
                        message: format!("unreadable line: {e}"),
                    });
                    let _ = write.write_all(refusal.as_bytes()).await;
                    break;
                }
                Some(Ok(None)) | None => break,
            },
            event = next_event(&mut events) => match event {
                Ok(line) => vec![line.to_string()],
                Err(broadcast::error::RecvError::Lagged(count)) => {
                    vec![to_line(&ControlEvent::Session {
                        session_id: shared.info.id,
                        event: SessionEvent::EventsDropped { count },
                        answer_id: None,
                        part: None,
                        offset: None,
                    })]
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
        };
        for line in out {
            if write.write_all(line.as_bytes()).await.is_err() {
                reader.abort();
                return;
            }
        }
    }
    reader.abort();
}

/// The next event the connection follows; never, while it follows none.
async fn next_event(
    events: &mut Option<broadcast::Receiver<Arc<str>>>,
) -> Result<Arc<str>, broadcast::error::RecvError> {
    match events {
        Some(events) => events.recv().await,
        None => std::future::pending().await,
    }
}

/// Socket files to remove when the process exits without dropping their
/// servers: a headless run ends with `std::process::exit`, which runs the C
/// library's exit handlers but no destructors.
mod exit_cleanup {
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, Once, PoisonError};

    static PATHS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    static HANDLER: Once = Once::new();

    pub(super) fn register(path: &Path) {
        HANDLER.call_once(|| {
            // SAFETY: `remove_all` is a plain `extern "C" fn()` that lives for
            // the whole process; registering it has no other effect.
            unsafe {
                libc::atexit(remove_all);
            }
        });
        paths().push(path.to_path_buf());
    }

    pub(super) fn unregister(path: &Path) {
        paths().retain(|p| p != path);
    }

    fn paths() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
        PATHS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    extern "C" fn remove_all() {
        // An exit while the lock is held elsewhere leaves the files; never
        // block or panic in an exit handler.
        if let Ok(paths) = PATHS.try_lock() {
            for path in paths.iter() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}
