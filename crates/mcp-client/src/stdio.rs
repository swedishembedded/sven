// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for connecting agents to tool
// servers that answer with more than anyone planned for, for its clients. If
// your team needs expertise in Model Context Protocol integration then you
// can procure our services by sending an email to info@swedishembedded.com.
//! A server on standard streams, whose answers have a limit that is said.
//!
//! A message is one line, and it has to be in memory whole before it can be
//! read, so there must be a most. `rmcp` drops a line past its own and tells
//! nobody: the call it answered ends in a timeout. [`Lines`] sits below
//! `rmcp`'s transport, looks at the outline of each line as it passes and,
//! when one is too long, puts an error for the request it answers in its
//! place. The rest of the line is read and dropped, and the connection goes
//! on.
//!
//! Which request that is stands in the line itself, but where is the
//! server's choice: many write `id` last. When only one request waits, it is
//! that one; otherwise the line is read on for it. A line that goes on past
//! [`GIVE_UP`] times the limit without naming one fails every request that
//! waits.

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{ready, Context, Poll};
use std::time::Duration;

use rmcp::model::{ErrorData, RequestId, ServerJsonRpcMessage};
use rmcp::service::{RxJsonRpcMessage, TxJsonRpcMessage};
use rmcp::transport::async_rw::AsyncRwTransport;
use rmcp::transport::Transport;
use rmcp::RoleClient;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout};

/// How long a server gets to end once its input is closed.
const END_GRACE: Duration = Duration::from_secs(3);

/// The requests sent and not answered.
type Waiting = Arc<Mutex<HashSet<RequestId>>>;

fn lock(waiting: &Waiting) -> std::sync::MutexGuard<'_, HashSet<RequestId>> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A server process, spoken to over its standard streams.
pub(crate) struct StdioServer {
    transport: AsyncRwTransport<RoleClient, Lines<ChildStdout>, ChildStdin>,
    waiting: Waiting,
    child: Child,
}

impl StdioServer {
    /// Speaks to `child`, started with its input and output piped. A line of
    /// more than `most` bytes is refused with the error `refusal`.
    pub(crate) fn new(mut child: Child, most: usize, refusal: String) -> std::io::Result<Self> {
        let missing = || std::io::Error::other("the server's streams are not piped");
        let stdin = child.stdin.take().ok_or_else(missing)?;
        let stdout = child.stdout.take().ok_or_else(missing)?;
        let waiting = Waiting::default();
        let lines = Lines::new(stdout, most, refusal, Arc::clone(&waiting));
        Ok(Self {
            // A line and its end. What is longer the transport drops, which
            // is how `Lines` has it drop the part it passed on.
            transport: AsyncRwTransport::new(lines, stdin).with_max_line_length(most + 1),
            waiting,
            child,
        })
    }
}

impl Transport<RoleClient> for StdioServer {
    type Error = std::io::Error;

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl std::future::Future<Output = Result<(), Self::Error>> + Send + 'static {
        if let TxJsonRpcMessage::<RoleClient>::Request(request) = &item {
            lock(&self.waiting).insert(request.id.clone());
        }
        self.transport.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        let message = self.transport.receive().await?;
        let answered = match &message {
            ServerJsonRpcMessage::Response(response) => Some(&response.id),
            ServerJsonRpcMessage::Error(error) => error.id.as_ref(),
            _ => None,
        };
        if let Some(id) = answered {
            lock(&self.waiting).remove(id);
        }
        Some(message)
    }

    /// Closes the server's input, which asks it to end, and kills it when it
    /// does not. (Dropped without this, it is killed at once: the command has
    /// `kill_on_drop`.)
    async fn close(&mut self) -> Result<(), Self::Error> {
        self.transport.close().await?;
        match tokio::time::timeout(END_GRACE, self.child.wait()).await {
            Ok(ended) => ended.map(drop),
            Err(_) => self.child.kill().await,
        }
    }
}

/// Passes the lines of `inner` on, one longer than `most` bytes as the error
/// `refusal` for the request it answers.
struct Lines<R> {
    inner: R,
    most: usize,
    refusal: String,
    waiting: Waiting,
    /// Read from `inner`, and how much of it is dealt with.
    piece: Vec<u8>,
    at: usize,
    /// To pass on before anything else.
    ours: Vec<u8>,
    outline: Outline,
    /// Bytes of the line so far.
    length: usize,
    /// The line is too long: the rest of it is dropped.
    dropping: bool,
    /// Whoever the dropped line answers was told.
    told: bool,
}

impl<R> Lines<R> {
    fn new(inner: R, most: usize, refusal: String, waiting: Waiting) -> Self {
        Self {
            inner,
            most,
            refusal,
            waiting,
            piece: Vec::with_capacity(PIECE),
            at: 0,
            ours: Vec::new(),
            outline: Outline::default(),
            length: 0,
            dropping: false,
            told: false,
        }
    }

    /// Goes from passing the line on to dropping it: the transport, which
    /// holds what was passed on, is made to drop that too.
    fn drop_line(&mut self) {
        self.dropping = true;
        self.told = false;
        let filler = (self.most + 2).saturating_sub(self.length);
        self.ours.resize(self.ours.len() + filler, b' ');
        self.ours.push(b'\n');
    }

    /// Tells whoever the dropped line answers, as soon as that is known.
    fn tell(&mut self, ended: bool) {
        if self.told || self.outline.is_request {
            return;
        }
        let waiting: Vec<RequestId> = match &self.outline.id {
            Some(id) => vec![id.clone()],
            None => lock(&self.waiting).iter().cloned().collect(),
        };
        let known = self.outline.id.is_some() || waiting.len() == 1;
        if !known && !ended && self.length <= self.most.saturating_mul(GIVE_UP) {
            return;
        }
        self.told = true;
        for id in waiting {
            let error = ErrorData::internal_error(self.refusal.clone(), None);
            let answer = ServerJsonRpcMessage::error(error, Some(id));
            if let Ok(line) = serde_json::to_vec(&answer) {
                self.ours.extend(line);
                self.ours.push(b'\n');
            }
        }
    }

    fn end_line(&mut self) {
        self.outline = Outline::default();
        self.length = 0;
        self.dropping = false;
    }
}

/// How many times the limit a line is read for the request it answers.
const GIVE_UP: usize = 8;

/// How much is read at a time.
const PIECE: usize = 64 * 1024;

impl<R: AsyncRead + Unpin> AsyncRead for Lines<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        loop {
            if !this.ours.is_empty() {
                let n = this.ours.len().min(out.remaining());
                out.put_slice(&this.ours[..n]);
                this.ours.drain(..n);
                return Poll::Ready(Ok(()));
            }
            if this.at == this.piece.len() {
                this.at = 0;
                this.piece.resize(PIECE, 0);
                let mut read = ReadBuf::new(&mut this.piece);
                let outcome = Pin::new(&mut this.inner).poll_read(cx, &mut read);
                let n = read.filled().len();
                this.piece.truncate(if outcome.is_ready() { n } else { 0 });
                ready!(outcome)?;
                if n == 0 {
                    return Poll::Ready(Ok(()));
                }
            }
            let rest = &this.piece[this.at..];
            let ends = rest.iter().position(|b| *b == b'\n');
            let line = &rest[..ends.unwrap_or(rest.len())];
            if this.dropping || this.length + line.len() > this.most {
                let more = line.len();
                this.outline.read(line);
                this.at += more + usize::from(ends.is_some());
                if !this.dropping {
                    this.drop_line();
                }
                this.length += more;
                this.tell(ends.is_some());
                if ends.is_some() {
                    this.end_line();
                }
                continue;
            }
            let n = (line.len() + usize::from(ends.is_some())).min(out.remaining());
            this.outline.read(&line[..n.min(line.len())]);
            out.put_slice(&rest[..n]);
            let ended = n > line.len();
            this.at += n;
            this.length += n;
            if ended {
                this.end_line();
            }
            return Poll::Ready(Ok(()));
        }
    }
}

/// What the outermost object of a JSON-RPC message says of whom it is for,
/// read as the message passes.
#[derive(Default)]
struct Outline {
    /// The request it answers.
    id: Option<RequestId>,
    /// It names a method: a request or a notification of the server's own.
    is_request: bool,
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// A key of the outermost object comes next.
    key_next: bool,
    /// What is being taken down, and the bytes of it.
    taking: Option<Taking>,
    taken: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Taking {
    Key,
    Id,
}

/// More than a key or an id is long.
const MOST_TAKEN: usize = 256;

impl Outline {
    fn read(&mut self, mut bytes: &[u8]) {
        while let Some((&byte, rest)) = bytes.split_first() {
            if self.in_string && self.taking.is_none() && !self.escaped {
                // Most of a long answer is one string.
                let Some(at) = bytes.iter().position(|b| matches!(b, b'"' | b'\\')) else {
                    return;
                };
                self.escaped = bytes[at] == b'\\';
                self.in_string = self.escaped;
                bytes = &bytes[at + 1..];
                continue;
            }
            bytes = rest;
            self.step(byte);
        }
    }

    fn step(&mut self, byte: u8) {
        if self.in_string {
            if self.escaped {
                self.escaped = false;
            } else if byte == b'\\' {
                self.escaped = true;
            } else if byte == b'"' {
                self.in_string = false;
                if self.taking == Some(Taking::Key) {
                    self.taking = None;
                    self.is_request |= self.taken == b"method";
                    return;
                }
            }
            self.take(byte);
            return;
        }
        let outermost = self.depth == 1;
        match byte {
            b'"' => {
                self.in_string = true;
                if outermost && self.key_next {
                    self.key_next = false;
                    self.taken.clear();
                    self.taking = Some(Taking::Key);
                    return;
                }
            }
            b':' if outermost && self.taken == b"id" => {
                self.taken.clear();
                self.taking = Some(Taking::Id);
                return;
            }
            b',' | b'}' if outermost => {
                if self.taking.take() == Some(Taking::Id) {
                    self.id = serde_json::from_slice(&self.taken).ok();
                }
                self.taken.clear();
                self.key_next = true;
                self.depth -= usize::from(byte == b'}');
                return;
            }
            b'{' | b'[' => {
                self.depth += 1;
                self.key_next = self.depth == 1;
            }
            b'}' | b']' => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        self.take(byte);
    }

    fn take(&mut self, byte: u8) {
        if self.taking.is_some() && self.taken.len() < MOST_TAKEN {
            self.taken.push(byte);
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::AsyncReadExt;

    use super::*;

    const MOST: usize = 200;

    /// What the transport reads of `sent`, delivered in pieces of `piece`
    /// bytes while the requests `waiting` wait, line by line.
    async fn passed(sent: &str, piece: usize, waiting: &[i64]) -> Vec<String> {
        let (mut server, ours) = tokio::io::duplex(piece);
        let sent = sent.to_string();
        tokio::spawn(async move {
            tokio::io::AsyncWriteExt::write_all(&mut server, sent.as_bytes())
                .await
                .unwrap();
        });
        let waiting = waiting.iter().map(|n| RequestId::Number(*n)).collect();
        let waiting = Arc::new(Mutex::new(waiting));
        let mut lines = Lines::new(ours, MOST, "too long".into(), waiting);
        let mut read = String::new();
        lines.read_to_string(&mut read).await.unwrap();
        read.lines().map(str::to_string).collect()
    }

    fn refused(line: &str) -> Option<i64> {
        let error: serde_json::Value = serde_json::from_str(line).ok()?;
        (error["error"]["message"] == "too long").then(|| error["id"].as_i64())?
    }

    /// Whatever stands where in the line and however it is cut up.
    #[tokio::test]
    async fn a_line_that_is_too_long_is_an_error_for_the_request_it_answers() {
        let filler = r#"\"id\":9,{"#.repeat(40);
        let result = format!(r#"{{"content":[{{"id":8,"text":"{filler}\\"}}],"id":7}}"#);
        let short = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
        for long in [
            format!(r#"{{"jsonrpc":"2.0","id":1,"result":{result}}}"#),
            format!(r#"{{"result":{result},"jsonrpc":"2.0","id" : 1}}"#),
        ] {
            for piece in [1, 7, 64, 4096] {
                for waiting in [&[1][..], &[1, 2, 3]] {
                    let lines =
                        passed(&format!("{short}\n{long}\n{short}\n"), piece, waiting).await;
                    assert_eq!(lines.first().unwrap(), short);
                    assert_eq!(lines.last().unwrap(), short);
                    assert!(lines[1].len() > MOST + 1, "the transport drops what it has");
                    assert_eq!(refused(&lines[2]), Some(1), "{lines:?}");
                    assert_eq!(lines.len(), 4);
                }
            }
        }
    }

    #[tokio::test]
    async fn a_line_that_never_ends_fails_whoever_waits() {
        let endless = format!(r#"{{"result":"{}"#, "x".repeat((GIVE_UP + 1) * MOST));
        let lines = passed(&endless, 64, &[4, 5]).await;
        let mut told: Vec<_> = lines[1..].iter().filter_map(|l| refused(l)).collect();
        told.sort_unstable();
        assert_eq!(told, [4, 5]);
    }

    /// A notification is no answer, and a line of the most is not too long.
    #[tokio::test]
    async fn nothing_else_is_refused() {
        let note = format!(r#"{{"method":"log","params":"{}"}}"#, "x".repeat(2 * MOST));
        assert_eq!(passed(&format!("{note}\n"), 64, &[1]).await.len(), 1);
        let most = format!(r#"{{"id":1,"result":"{}"}}"#, "x".repeat(MOST - 20));
        assert_eq!(most.len(), MOST);
        assert_eq!(passed(&format!("{most}\n"), 64, &[1]).await, [most]);
    }
}
