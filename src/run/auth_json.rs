// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven auth login --json`: the sign-in spoken as JSON lines on standard
//! output, for a program that signs sven in for the person (an editor). It
//! opens the links it is given and, when asked, writes the code the person
//! pasted as one line to standard input. The sign-in itself is the one
//! `sven auth login` runs; only who opens links and reads codes differs.
//!
//! One object per line, each with an `event`:
//!
//! - `{"event":"open","url":U,"paste":false}`: open `U` in the person's
//!   browser; it comes back to this machine by itself.
//! - `{"event":"open","url":U,"paste":true}`: open `U`; the page shows a
//!   code for the person to paste.
//! - `{"event":"code"}`: write the pasted code and a newline to standard
//!   input.
//! - `{"event":"message","text":T}`: a line for the person.
//! - `{"event":"signed_in","server":S,"name":N,"account":A}`: done; the
//!   sign-in is saved where `sven rc` reads it.
//! - `{"event":"error","message":M}`: the sign-in failed (the exit status
//!   is non-zero too).

use std::rc::Rc;

use sven_remote::login::Terminal;
use tokio::io::{AsyncBufRead, AsyncBufReadExt as _};

/// Where events go: standard output in `sven auth login --json`.
pub(crate) type Emit = Rc<dyn Fn(serde_json::Value)>;

/// Writes one event as a line of standard output, flushed.
pub(crate) fn stdout() -> Emit {
    Rc::new(|event| {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{event}");
        let _ = out.flush();
    })
}

/// The program signing sven in, as the person's browser and keyboard.
pub(crate) struct JsonTerminal<R> {
    /// The program's browser cannot reach this machine (a container, a
    /// remote): the page shows a code to paste instead.
    paste: bool,
    emit: Emit,
    input: R,
}

impl<R> JsonTerminal<R> {
    pub(crate) fn new(paste: bool, emit: Emit, input: R) -> Self {
        Self { paste, emit, input }
    }
}

#[async_trait::async_trait(?Send)]
impl<R: AsyncBufRead + Unpin> Terminal for JsonTerminal<R> {
    fn prefers_paste(&self) -> bool {
        self.paste
    }

    fn open_browser(&self, url: &str) -> bool {
        (self.emit)(serde_json::json!({ "event": "open", "url": url, "paste": false }));
        true
    }

    fn show_link(&self, url: &str) {
        (self.emit)(serde_json::json!({ "event": "open", "url": url, "paste": true }));
    }

    async fn read_code(&mut self) -> anyhow::Result<String> {
        (self.emit)(serde_json::json!({ "event": "code" }));
        let mut line = String::new();
        let read = self.input.read_line(&mut line).await?;
        anyhow::ensure!(read > 0, "no code was given: standard input ended");
        Ok(line.trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn recorder() -> (Emit, Rc<RefCell<Vec<serde_json::Value>>>) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let into = Rc::clone(&seen);
        (Rc::new(move |event| into.borrow_mut().push(event)), seen)
    }

    #[tokio::test]
    async fn links_and_the_code_go_through_the_program() {
        let (emit, seen) = recorder();
        let mut terminal = JsonTerminal::new(true, emit, &b"  ABCD-1234 \n"[..]);
        assert!(terminal.prefers_paste());
        terminal.show_link("https://sven.example/authorize?x=1");
        assert!(terminal.open_browser("https://sven.example/authorize?x=2"));
        assert_eq!(terminal.read_code().await.unwrap(), "ABCD-1234");
        assert_eq!(
            *seen.borrow(),
            [
                serde_json::json!({"event": "open", "url": "https://sven.example/authorize?x=1", "paste": true}),
                serde_json::json!({"event": "open", "url": "https://sven.example/authorize?x=2", "paste": false}),
                serde_json::json!({"event": "code"}),
            ]
        );
    }

    #[tokio::test]
    async fn no_code_when_the_program_closes_its_input() {
        let (emit, _) = recorder();
        let mut terminal = JsonTerminal::new(true, emit, &b""[..]);
        let error = terminal.read_code().await.unwrap_err();
        assert!(
            error.to_string().contains("standard input ended"),
            "{error}"
        );
    }
}
