// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements dependable terminal tools for agent work
// for its clients. If your team needs expertise in testing interactive
// terminal programs then you can procure our services by sending an email
// to info@swedishembedded.com.
//! SL-SPEC-004 VER-5: the `sven` binary in a pseudo-terminal against the
//! scripted model: start, answer an approval, steer, open the session
//! library, the work view and the changes view, resize, quit. Every step
//! waits for what the screen shows; the deadline only bounds a failure.

#![cfg(unix)]

use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, CommandBuilder, MasterPty, PtySize};

/// How long a step may take before the test fails: generous, for a machine
/// many times slower than a developer's.
const DEADLINE: Duration = Duration::from_secs(120);

struct Screen {
    parser: vt100::Parser,
    output: Receiver<Vec<u8>>,
    input: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl Screen {
    fn start(dir: &Path, rows: u16, cols: u16) -> Self {
        Self::start_with(dir, rows, cols, None)
    }

    /// As `start`, with `path` as the only directory programs are found in
    /// when it is given, so what is installed on this machine decides nothing.
    fn start_with(dir: &Path, rows: u16, cols: u16, path: Option<&Path>) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("a pseudo-terminal");
        let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_sven"));
        command.cwd(dir);
        command.env("HOME", dir);
        command.env("XDG_RUNTIME_DIR", dir);
        command.env("TERM", "xterm-256color");
        if let Some(path) = path {
            command.env("PATH", path);
        }
        command.env(
            "SVEN_MOCK_RESPONSES",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mock_responses.yaml"
            ),
        );
        command.args(["--model", "mock", "--approval", "manual"]);
        let child = pair.slave.spawn_command(command).expect("sven starts");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("a reader");
        let input = pair.master.take_writer().expect("a writer");
        let (tx, output) = channel();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            while let Ok(n @ 1..) = reader.read(&mut chunk) {
                if tx.send(chunk[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            parser: vt100::Parser::new(rows, cols, 0),
            output,
            input,
            master: pair.master,
            child,
        }
    }

    fn text(&self) -> String {
        self.parser.screen().contents()
    }

    /// Reads output until the screen shows `want`.
    fn wait_for(&mut self, want: &str) {
        let deadline = Instant::now() + DEADLINE;
        while !self.text().contains(want) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the screen never showed {want:?}; it shows:\n{}",
                self.text()
            );
            if let Ok(bytes) = self
                .output
                .recv_timeout(left.min(Duration::from_millis(200)))
            {
                self.parser.process(&bytes);
            }
        }
    }

    /// Reads output until the screen no longer shows `gone`.
    fn wait_until_gone(&mut self, gone: &str) {
        let deadline = Instant::now() + DEADLINE;
        while self.text().contains(gone) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the screen still shows {gone:?}:\n{}",
                self.text()
            );
            if let Ok(bytes) = self
                .output
                .recv_timeout(left.min(Duration::from_millis(200)))
            {
                self.parser.process(&bytes);
            }
        }
    }

    /// Closes the view titled `title` with Esc and waits until it is gone:
    /// a key sent right after a lone Esc would read as an Alt chord.
    fn close(&mut self, title: &str) {
        self.send(ESC);
        self.wait_until_gone(title);
    }

    fn send(&mut self, bytes: &[u8]) {
        self.input.write_all(bytes).unwrap();
        self.input.flush().unwrap();
    }

    fn type_line(&mut self, text: &str) {
        self.send(text.as_bytes());
        self.send(b"\r");
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        self.parser.screen_mut().set_size(rows, cols);
    }
}

/// A test that ends without `/quit`, or fails, stops its sven: nothing it
/// started outlives it.
impl Drop for Screen {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

const ESC: &[u8] = b"\x1b";
const F6: &[u8] = b"\x1b[17~";
const F7: &[u8] = b"\x1b[18~";
const CTRL_R: &[u8] = b"\x12";

#[test]
fn a_person_works_in_the_terminal_from_start_to_quit() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::start(dir.path(), 30, 110);
    s.wait_for("mock");

    // A read-only command runs without asking.
    s.type_line("run ls");
    s.wait_for("Directory listing completed successfully.");

    // A command that is not read-only is put to the person, who allows it.
    s.type_line("run a waiting command");
    s.wait_for("Allow ExecuteShell");
    s.send(b"1");
    s.send(b"\r");
    s.wait_until_gone("Questions from agent");

    // Steer: sent while the command runs, or as the next message if the
    // turn ended first; either way the correction is answered.
    s.type_line("correction: say so when you are done");
    s.wait_for("Correction taken.");
    s.wait_for("The waiting command finished.");

    // The views open and close.
    s.send(CTRL_R);
    s.wait_for("LIBRARY");
    s.close("LIBRARY");
    s.send(F7);
    s.wait_for("WORK");
    s.close("WORK");
    s.send(F6);
    s.wait_for("CHANGES");
    s.close("CHANGES");

    // A smaller terminal is drawn again.
    s.resize(24, 80);
    s.wait_for("Correction taken.");

    s.type_line("/quit");
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(status) = s.child.try_wait().unwrap() {
            assert!(status.success(), "sven quits cleanly: {status:?}");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "sven did not quit:\n{}",
            s.text()
        );
        if let Ok(bytes) = s.output.recv_timeout(Duration::from_millis(200)) {
            s.parser.process(&bytes);
        }
    }
}

/// SL-SPEC-011 VER-7: the command menu in a narrow and in a wide terminal. A
/// built-in command is offered by its path in 50 columns; in 200 columns a
/// command whose program is missing here is offered with why it cannot run.
#[test]
fn the_command_menu_is_offered_in_a_narrow_and_a_wide_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let no_programs = tempfile::tempdir().unwrap();
    let mut s = Screen::start_with(dir.path(), 24, 50, Some(no_programs.path()));
    s.wait_for("mock");

    s.send(b"/rev");
    s.wait_for("/review");

    // The menu closes, and the line is emptied before the next command.
    s.send(ESC);
    s.wait_until_gone("/review");
    s.send(&[0x7f; 12]);
    s.resize(40, 200);
    s.send(b"/zephyr/b");
    s.wait_for("/zephyr/build");
    // The whole reason, which a narrow popup used to cut short.
    s.wait_for("not here:");
    s.wait_for("west");
}
