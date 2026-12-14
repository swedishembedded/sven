// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A client of a session's local control socket.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sven_control::{ControlCommand, ControlEvent, SessionInfo};
use tokio::io::{AsyncWriteExt as _, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use uuid::Uuid;

use super::{read_line, to_line};

/// How long a client tries to reach its session again after the connection
/// dropped, while the socket is there.
pub const REATTACH_WINDOW: Duration = Duration::from_secs(10);
/// How long it waits between tries.
const RETRY: Duration = Duration::from_millis(200);

/// One connection to a session's control socket.
pub struct ControlClient {
    path: PathBuf,
    session: SessionInfo,
    lines: mpsc::Receiver<std::io::Result<Option<String>>>,
    write: OwnedWriteHalf,
    reader: tokio::task::JoinHandle<()>,
}

/// Why a client is no longer connected to its session, for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detached {
    /// The session is over (it said so, or its socket is gone), as opposed
    /// to one the client could not reach or a different session.
    pub ended: bool,
    pub reason: String,
}

impl std::fmt::Display for Detached {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for Detached {}

/// How a client reached its session again.
#[derive(Debug)]
pub enum Reattach {
    /// The same session, on a new connection.
    Same(ControlClient),
    /// Not at all, and why.
    Lost(Detached),
}

impl ControlClient {
    /// Connects to the socket at `path` and reads which session it serves.
    ///
    /// # Errors
    ///
    /// Nothing listens at `path`, or what answers is not a control socket
    /// serving one session.
    pub async fn connect(path: &Path) -> anyhow::Result<Self> {
        let stream = UnixStream::connect(path)
            .await
            .map_err(|e| anyhow::anyhow!("cannot reach a session at {}: {e}", path.display()))?;
        let (read, write) = stream.into_split();
        let (lines_tx, mut lines) = mpsc::channel(256);
        // Lines are read on a task of their own, so waiting for one can be
        // given up without losing what was half read.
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
        let first = match lines.recv().await {
            Some(Ok(Some(line))) => line,
            _ => {
                reader.abort();
                anyhow::bail!("{} closed before it named its session", path.display());
            }
        };
        let session = match serde_json::from_str::<ControlEvent>(&first) {
            Ok(ControlEvent::SessionList { mut sessions }) if sessions.len() == 1 => {
                sessions.remove(0)
            }
            _ => {
                reader.abort();
                anyhow::bail!("{} is not the control socket of a session", path.display());
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            session,
            lines,
            write,
            reader,
        })
    }

    /// The session this connection reached, as it named itself.
    #[must_use]
    pub fn session(&self) -> &SessionInfo {
        &self.session
    }

    /// The session's id.
    #[must_use]
    pub fn session_id(&self) -> Uuid {
        self.session.id
    }

    /// Sends `command`.
    ///
    /// # Errors
    ///
    /// The connection is gone.
    pub async fn send(&mut self, command: &ControlCommand) -> std::io::Result<()> {
        self.write.write_all(to_line(command).as_bytes()).await
    }

    /// The next line the session sent, as written and as read; `None` once
    /// the connection is closed. Cancel-safe.
    ///
    /// # Errors
    ///
    /// The connection failed, or the session sent a line that is too long
    /// or not UTF-8.
    pub async fn next(&mut self) -> std::io::Result<Option<(String, ControlEvent)>> {
        match self.lines.recv().await {
            Some(Ok(Some(line))) => {
                // An event this build does not know reads as `Unknown`; a line
                // that is not an event at all is the session's fault.
                let event = serde_json::from_str(&line).map_err(|e| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string())
                })?;
                Ok(Some((line, event)))
            }
            Some(Ok(None)) | None => Ok(None),
            Some(Err(e)) => Err(e),
        }
    }

    /// Connects again to the socket this client used, after its connection
    /// dropped: tried for [`REATTACH_WINDOW`] while the socket is there, and
    /// accepted only when it serves the same session.
    pub async fn reattach(&self) -> Reattach {
        reattach(&self.path, self.session.id, REATTACH_WINDOW).await
    }
}

impl std::fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlClient")
            .field("path", &self.path)
            .field("session", &self.session.id)
            .finish_non_exhaustive()
    }
}

impl Drop for ControlClient {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// Reaches session `expected` at `path` again within `window`.
pub(super) async fn reattach(path: &Path, expected: Uuid, window: Duration) -> Reattach {
    let deadline = tokio::time::Instant::now() + window;
    loop {
        if !path.exists() {
            return Reattach::Lost(Detached {
                ended: true,
                reason: format!(
                    "the session ended: its control socket {} is gone",
                    path.display()
                ),
            });
        }
        let failure = match ControlClient::connect(path).await {
            Ok(client) if client.session_id() == expected => return Reattach::Same(client),
            Ok(client) => {
                return Reattach::Lost(Detached {
                    ended: false,
                    reason: format!(
                        "{} now serves another session ({}), not {expected}",
                        path.display(),
                        client.session_id()
                    ),
                })
            }
            Err(e) => e,
        };
        if tokio::time::Instant::now() >= deadline {
            return Reattach::Lost(Detached {
                ended: false,
                reason: format!(
                    "could not reach the session again within {} s: {failure:#}",
                    window.as_secs()
                ),
            });
        }
        tokio::time::sleep(RETRY).await;
    }
}
