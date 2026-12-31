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

    /// As `start`, with `args` after the model's.
    fn start_args(dir: &Path, rows: u16, cols: u16, args: &[&str]) -> Self {
        Self::start_full(dir, rows, cols, None, args)
    }

    /// As `start`, with `path` as the only directory programs are found in
    /// when it is given, so what is installed on this machine decides nothing.
    fn start_with(dir: &Path, rows: u16, cols: u16, path: Option<&Path>) -> Self {
        Self::start_full(dir, rows, cols, path, &[])
    }

    fn start_full(dir: &Path, rows: u16, cols: u16, path: Option<&Path>, args: &[&str]) -> Self {
        let args = [&["--approval", "manual"], args].concat();
        Self::start_as(dir, rows, cols, path, &args)
    }

    /// Starts sven with exactly `args` after the model's: nothing says how it
    /// asks unless they do.
    fn start_as(dir: &Path, rows: u16, cols: u16, path: Option<&Path>, args: &[&str]) -> Self {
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
        // Every directory sven reads or writes is this test's: the test
        // targets point the XDG directories elsewhere for the whole run, and
        // a sven that read those would not see the sign-in written here.
        command.env("HOME", dir);
        command.env("XDG_RUNTIME_DIR", dir);
        command.env("XDG_CONFIG_HOME", dir.join(".config"));
        command.env("XDG_DATA_HOME", dir.join(".local/share"));
        command.env("XDG_CACHE_HOME", dir.join(".cache"));
        command.env("XDG_STATE_HOME", dir.join(".local/state"));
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
        command.args(["--model", "mock"]);
        command.args(args);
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

    /// Closes the view in focus, which shows `shown`, with Esc and waits
    /// until it is gone: a key sent right after a lone Esc would read as an
    /// Alt chord.
    fn close(&mut self, shown: &str) {
        self.send(ESC);
        self.wait_until_gone(shown);
    }

    /// `Ctrl+W` and then `keys`, a window command.
    fn window(&mut self, keys: &[u8]) {
        self.send(CTRL_W);
        self.send(keys);
    }

    /// How often `text` shows on the screen.
    fn count(&self, text: &str) -> usize {
        self.text().matches(text).count()
    }

    /// Puts focus on the chat's empty input box from any pane: the pane to
    /// the left is the chat, `i` goes to its input box (vim profile), and
    /// `Ctrl+U` empties the line, also of an `i` typed into a box that had
    /// focus already.
    fn focus_input(&mut self) {
        self.window(b"h");
        self.send(b"i");
        self.send(b"\x15");
    }

    /// Types `/quit` in the chat's input box and waits until sven ends,
    /// cleanly.
    fn quit(&mut self) {
        self.focus_input();
        self.type_line("/quit");
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "sven quits cleanly: {status:?}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "sven did not quit:\n{}",
                self.text()
            );
            if let Ok(bytes) = self.output.recv_timeout(Duration::from_millis(200)) {
                self.parser.process(&bytes);
            }
        }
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
const CTRL_W: &[u8] = b"\x17";

/// What the empty work view says, in its pane (SL-SPEC-012 PH-1).
const WORK: &str = "Runs, loops and agents";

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

    // The views open in panes beside the chat and close (SL-SPEC-012).
    s.send(CTRL_R);
    s.wait_for("library ·");
    s.close("library ·");
    s.send(F7);
    s.wait_for(WORK);
    s.close(WORK);
    s.send(F6);
    s.wait_for("changes");
    s.close("changes ·");

    // A smaller terminal is drawn again.
    s.resize(24, 80);
    s.wait_for("Correction taken.");

    s.quit();
}

/// SL-SPEC-012 VER-W4: the window commands in the binary. A view opens
/// beside the chat; focus moves; a message is sent with the view open; a
/// split, the resize mode, zoom, a small and a large terminal, a second tab
/// and back, closing down to one pane; and in the same folder the next start
/// brings the layout and the conversation back, unless the command line
/// gives a prompt, whose conversation is then the one in focus.
/// The first start asks how sven works, the answer is kept,
/// and the next start asks nothing.
#[test]
fn the_first_start_asks_if_sven_asks_and_the_next_one_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let start = || Screen::start_as(dir.path(), 30, 110, None, &[]);
    let mut first = start();
    first.wait_for("Ask me before each command");
    // Haste chooses nothing.
    first.type_line("");
    first.type_line("1");
    first.wait_for("mock");
    first.type_line("run a waiting command");
    first.wait_for("Allow ExecuteShell");
    drop(first);
    let kept = std::fs::read_to_string(dir.path().join(".config/sven/config.yaml")).unwrap();
    assert!(kept.contains("approval: manual"), "{kept}");

    let mut next = start();
    next.wait_for("mock");
    assert!(!next.text().contains("1 or 2:"), "{}", next.text());
}

#[test]
fn the_window_commands_work_and_the_next_start_restores_them() {
    let dir = tempfile::tempdir().unwrap();
    // A project folder, where the window state is kept (RST-2).
    std::fs::create_dir(dir.path().join(".sven")).unwrap();
    let mut s = Screen::start(dir.path(), 30, 110);
    s.wait_for("mock");

    s.send(F7);
    s.wait_for(WORK);
    s.window(b"h");
    s.type_line("run ls");
    s.wait_for("Directory listing completed successfully.");

    // A split of the work view: two of them.
    s.window(b"l");
    s.window(b"s");
    let deadline = Instant::now() + DEADLINE;
    while s.count(WORK) < 2 {
        assert!(Instant::now() < deadline, "no split:\n{}", s.text());
        if let Ok(bytes) = s.output.recv_timeout(Duration::from_millis(200)) {
            s.parser.process(&bytes);
        }
    }

    // The resize mode moves a border, and Esc ends it: the next window
    // command is one again.
    s.window(b"e");
    s.wait_for("resize: h j k l");
    s.send(b"j");
    s.close("resize: h j k l");

    // Zoom and its end.
    s.window(b"z");
    s.wait_for("[Z]");
    s.window(b"z");
    s.wait_until_gone("[Z]");

    // A small terminal folds the panes; a large one shows them again.
    s.resize(20, 60);
    s.wait_for("work");
    s.resize(40, 120);
    s.wait_for(WORK);

    // A second tab, and back to the first.
    s.window(b"t");
    s.wait_for("[2 ");
    s.window(b"1");
    s.wait_for("[1 ");

    // Close the second work pane: one work view beside the chat.
    s.window(b"c");
    let deadline = Instant::now() + DEADLINE;
    while s.count(WORK) > 1 {
        assert!(Instant::now() < deadline, "not closed:\n{}", s.text());
        if let Ok(bytes) = s.output.recv_timeout(Duration::from_millis(200)) {
            s.parser.process(&bytes);
        }
    }
    s.quit();
    drop(s);

    // The next start in this folder: the layout and the conversation.
    let mut s = Screen::start(dir.path(), 40, 120);
    s.wait_for(WORK);
    s.wait_for("Directory listing completed successfully.");
    s.wait_for("2 work");
    s.quit();
    drop(s);

    // A prompt on the command line: its conversation is the one in focus.
    let mut s = Screen::start_args(dir.path(), 40, 120, &["hello"]);
    s.wait_for("hello from sven mock agent");
    assert!(
        !s.text()
            .contains("Directory listing completed successfully."),
        "the earlier conversation is not the one shown:\n{}",
        s.text()
    );
    s.quit();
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

/// The (method, path) of every request a scripted server took.
type Requests = std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>;

/// A scripted server that the terminal in `home` is signed in to: it answers
/// `whoami` that the account requires recording, and keeps every request
/// (SL-SPEC-014 LOC-3: sven reads no such setting).
fn signed_in(home: &Path) -> (sven_test_support::http::Server, Requests) {
    use sven_test_support::http::{Response, Server};
    let seen: Requests = Default::default();
    let held = std::sync::Arc::clone(&seen);
    let server = Server::start(move |request| {
        held.lock()
            .unwrap()
            .push((request.method.clone(), request.path.clone()));
        let path = request.path.split('?').next().unwrap().to_string();
        match (request.method.as_str(), path.as_str()) {
            ("GET", "/api/whoami") => Response::new(200).body(
                r#"{"workspace_id":"6f1b7a52-0a56-4a7e-9a39-7c1c7a2f9d10","workspace_name":"box","account":"Acme AB","record_terminal_sessions":"required"}"#,
            ),
            ("POST", "/api/environment") => Response::new(200)
                .body(r#"{"environment_id":"0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01"}"#),
            ("POST", "/api/conversations") => {
                let new: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                Response::new(201).body(
                    serde_json::json!({"id": new["id"], "created_at": "2026-12-26T00:00:00Z"})
                        .to_string(),
                )
            }
            ("GET", "/api/journal") => {
                Response::new(200).body(r#"{"head":0,"entries":[]}"#)
            }
            ("POST", "/api/journal") => {
                let batch: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                let list = batch["entries"].as_array().unwrap();
                let head = list.last().and_then(|e| e["seq"].as_u64()).unwrap_or(0);
                let receipt = serde_json::json!({"conversation": list[0]["conversation"], "head": head, "accepted": list.len()});
                Response::new(200).body(serde_json::json!({"conversations": [receipt]}).to_string())
            }
            _ => Response::new(204),
        }
    });
    let config = home.join(".config/sven");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("remote.yaml"),
        format!(
            "server: {url}\ncontrol_url: {url}/api\nopenai_base_url: {url}/v1\ntoken: computer-key\nworkspace_id: 6f1b7a52-0a56-4a7e-9a39-7c1c7a2f9d10\nworkspace_name: box\naccount: Acme AB\n",
            url = server.url()
        ),
    )
    .unwrap();
    (server, seen)
}

/// LOC-1 to LOC-3: a signed-in interactive start is local and the status line
/// says so, though the server answers that it requires recording; `--share`
/// shares it from the start and the status line says that.
#[test]
fn a_signed_in_terminal_is_local_until_it_is_asked_to_share() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, seen) = signed_in(dir.path());
    let mut s = Screen::start(dir.path(), 30, 110);
    s.wait_for("sven local");
    s.type_line("run ls");
    s.wait_for("Directory listing completed successfully.");
    s.quit();
    assert!(
        !seen
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "POST" && p.starts_with("/api/conversations")),
        "nothing of a local session is sent"
    );

    let dir = tempfile::tempdir().unwrap();
    let (_server, seen) = signed_in(dir.path());
    let mut s = Screen::start_args(dir.path(), 30, 110, &["--share"]);
    s.wait_for("sven shared");
    s.type_line("run ls");
    s.wait_for("Directory listing completed successfully.");
    s.quit();
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "POST" && p.starts_with("/api/conversations")),
        "--share records the session"
    );
}

/// SL-SPEC-014 TRM-1 to TRM-4 (SL-SPEC-004 VER-5): the model writes a plan,
/// the work view opens by itself one time, the person plays it, the second
/// step rests Blocked, and the person tries it again and marks it done. At
/// 80x24, and again at a small size. No account: the loop runs on the local
/// journal.
#[test]
fn a_plan_appears_the_work_view_opens_once_and_a_blocked_step_is_decided() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::start(dir.path(), 24, 80);
    s.wait_for("mock");

    s.type_line("write a two step plan");
    s.wait_for("The plan is ready.");
    // The work view opened beside the chat without a key (TRM-2), with the
    // plan's header and steps (TRM-1). The step's text wraps in the narrow
    // detail column, so only its start is looked for.
    s.wait_for("two-things");
    s.wait_for("Do the first");

    // It opened without taking focus (TRM-2): the person moves to it and
    // closes it, and it does not open again for this conversation.
    s.window(b"l");
    s.close("two-things");
    s.focus_input();
    s.type_line("hello");
    s.wait_for("hello from sven mock agent");
    assert_eq!(s.count("two-things"), 0, "the view stays closed");

    // Play: the first step completes, the second rests Blocked (TRM-4).
    s.send(F7);
    s.wait_for("two-things");
    s.send(b"p");
    s.wait_for("needs you");
    s.wait_for("Loop needs you");

    // Try again: the person selects the step that waits (the selection does
    // not move by itself), a second attempt blocks again; then mark it done.
    s.send(b"j");
    s.send(b"t");
    s.wait_for("attempt 2");
    s.wait_for("needs you");
    s.send(b"d");
    s.wait_for("done");

    // A small terminal draws it again.
    s.resize(18, 60);
    s.wait_for("two-things");
    s.quit();
}
