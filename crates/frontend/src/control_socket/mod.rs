// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for watching and correcting an
// autonomous agent while it works, for its clients. If your team needs
// expertise in supervising agent runs then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The control protocol on a local socket: one running session, served to
//! the programs of the user it runs as, with no server in between.
//!
//! A session started with `--control-socket PATH` listens on a Unix socket
//! at `PATH` ([`ControlServer`]); `sven attach PATH` connects to it
//! ([`ControlClient`]). The wire is the control protocol of
//! [`sven_control`], one JSON object per line (at most [`MAX_LINE`] bytes):
//! [`ControlCommand`](sven_control::ControlCommand)s in, [`ControlEvent`](sven_control::ControlEvent)s out.
//!
//! * On connecting, the session says who it is: its first line is a
//!   `session_list` naming exactly one session, its durable id, mode, state
//!   and working directory. A client that reconnects compares the id and
//!   knows whether it reached the same session.
//! * `attach` (that id) answers the conversation so far as one `history`
//!   event, then every event of the session as it happens; `subscribe`
//!   sends the events without the history, `unsubscribe` stops them.
//! * `send_input` (that id, `text`) is the person's message. With `steer`
//!   it is handed to the turn running at its next safe point, or, when no
//!   turn runs or the turn ends before taking it, sent as the next message;
//!   without `steer` it is refused while a turn runs, as a server would.
//!   Every client may send: the protocol has no single writer, and messages
//!   from several clients are taken in the order they arrive.
//! * `list_sessions` answers the `session_list` again.
//!
//! Nothing else is offered: every other command is answered with a
//! `node_error` and changes nothing, and a line that is not a control
//! command closes the connection. The socket gives whoever connects no reach
//! beyond the session's own conversation: no shell, no files, no tool
//! approvals, no new session. It is created `0600` and the session takes
//! connections only from processes of its own user.
//!
//! Error codes of `node_error`: [`REFUSED`] (a command this socket does not
//! offer, or one it cannot take as sent), [`NOT_FOUND`] (another session's
//! id), [`CONFLICT`] (a message the session cannot take now: a turn is
//! running and the message does not steer, or the session has ended) and
//! [`BUSY`] (too many messages waiting to be taken).

#[cfg(unix)]
mod client;
mod history;
#[cfg(unix)]
mod server;

#[cfg(unix)]
pub use client::{ControlClient, Detached, Reattach};
pub use history::history_entries;
#[cfg(unix)]
pub use server::{ControlServer, Intervention};

/// The session a socket serves, as its first line names it.
#[derive(Debug, Clone)]
pub struct ServedSession {
    /// The session's durable id.
    pub id: uuid::Uuid,
    pub mode: sven_vocab::AgentMode,
    pub working_dir: Option<String>,
}

/// The longest line either side sends or takes, in bytes.
pub const MAX_LINE: usize = 1024 * 1024;

/// `node_error` code: the socket does not offer the command, or cannot take
/// it as sent.
pub const REFUSED: u32 = 400;
/// `node_error` code: the command names a session this socket does not
/// serve.
pub const NOT_FOUND: u32 = 404;
/// `node_error` code: the session cannot take the message now.
pub const CONFLICT: u32 = 409;
/// `node_error` code: too many messages are waiting to be taken.
pub const BUSY: u32 = 429;

/// Reads one line of at most [`MAX_LINE`] bytes, without its line feed.
/// `None` at the end of the stream; an error for a longer line or one that
/// is not UTF-8.
#[cfg(unix)]
async fn read_line<R>(reader: &mut R) -> std::io::Result<Option<String>>
where
    R: tokio::io::AsyncBufRead + Unpin,
{
    use tokio::io::AsyncBufReadExt as _;
    use tokio::io::AsyncReadExt as _;

    let mut line = Vec::new();
    let read = (&mut *reader)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut line)
        .await?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if line.len() > MAX_LINE {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("a line longer than {MAX_LINE} bytes"),
        ));
    }
    String::from_utf8(line)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

/// `value` as one line of the wire.
#[cfg(unix)]
fn to_line(value: &impl serde::Serialize) -> String {
    let mut line = serde_json::to_string(value).unwrap_or_default();
    line.push('\n');
    line
}

#[cfg(all(test, unix))]
mod tests;
