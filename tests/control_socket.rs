// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for watching and correcting an
// autonomous agent while it works, for its clients. If your team needs
// expertise in supervising agent runs then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Spec: a headless run started with `--control-socket` serves its one
//! session there. A person attaches, sees the conversation, sends a
//! correction that steers the running turn and detaches; the run goes on,
//! answers the correction, and records it in its trajectory as the person's
//! intervention. `sven attach` is that person's terminal, and
//! `sven attach --events` a program's read-only follower.

#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const PROMPT: &str = "run a waiting command";
const CORRECTION: &str = "correction: say so when you are done";

fn sven(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sven"));
    command
        .current_dir(dir)
        .env("HOME", dir)
        .env(
            "SVEN_MOCK_RESPONSES",
            concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mock_responses.yaml"
            ),
        )
        .env("XDG_RUNTIME_DIR", dir);
    command
}

/// A headless run of the mock agent on `PROMPT`, serving `socket`.
fn served_run(dir: &Path, socket: &Path, trace: &Path) -> Child {
    let child = sven(dir)
        .args([
            "--headless",
            "--model",
            "mock",
            "--output-format",
            "compact",
        ])
        .arg("--control-socket")
        .arg(socket)
        .arg("--output-trace")
        .arg(trace)
        .arg(PROMPT)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sven starts");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the socket never appeared");
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

/// A raw client of the socket: one JSON object per line each way.
struct Client {
    lines: BufReader<UnixStream>,
    write: UnixStream,
}

impl Client {
    fn connect(socket: &Path) -> Self {
        let stream = UnixStream::connect(socket).expect("connects");
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        Self {
            write: stream.try_clone().unwrap(),
            lines: BufReader::new(stream),
        }
    }

    fn send(&mut self, command: Value) {
        writeln!(self.write, "{command}").unwrap();
    }

    fn next(&mut self) -> Value {
        let mut line = String::new();
        assert!(self.lines.read_line(&mut line).unwrap() > 0, "closed");
        serde_json::from_str(&line).expect("a JSON event")
    }

    /// Reads events until one satisfies `want`, which it returns.
    fn until(&mut self, want: impl Fn(&Value) -> bool) -> Value {
        loop {
            let event = self.next();
            if want(&event) {
                return event;
            }
        }
    }
}

/// The session event `event` carries, by its variant name.
fn session_event<'a>(event: &'a Value, variant: &str) -> Option<&'a Value> {
    (event["type"] == "session")
        .then(|| &event["event"])
        .and_then(|inner| inner.get(variant).or((inner == variant).then_some(inner)))
}

fn wait_ok(mut child: Child) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "the run failed: {status:?}");
            return;
        }
        assert!(Instant::now() < deadline, "the run never ended");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The user steps of the trajectory at `trace`, in order.
fn user_steps(trace: &Path) -> Vec<Value> {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(trace).unwrap()).unwrap();
    doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["source"] == "user")
        .cloned()
        .collect()
}

fn assert_marked_as_intervention(trace: &Path) {
    let users = user_steps(trace);
    assert_eq!(users.len(), 2, "{users:#?}");
    assert_eq!(users[0]["message"], PROMPT);
    assert!(users[0]["extra"]["sven"].get("intervention").is_none());
    let correction = &users[1];
    assert_eq!(correction["message"], CORRECTION);
    let sven = &correction["extra"]["sven"];
    assert_eq!(sven["origin"], "human", "{correction:#}");
    assert_eq!(sven["intervention"]["source"], "control-socket");
    assert_eq!(sven["intervention"]["delivery"], "steer");
    assert_eq!(sven["intervention"]["sent_at"].as_array().unwrap().len(), 1);
}

fn scratch() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("s.sock");
    let trace = dir.path().join("trace.json");
    (dir, socket, trace)
}

#[test]
fn a_person_steers_a_headless_run_through_its_socket_and_the_run_records_it() {
    let (dir, socket, trace) = scratch();
    let run = served_run(dir.path(), &socket, &trace);

    let mode = std::fs::metadata(&socket).unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);

    // The session names itself first; attaching replays the conversation.
    let mut person = Client::connect(&socket);
    let hello = person.next();
    assert_eq!(hello["type"], "session_list");
    let id = hello["sessions"][0]["id"].as_str().unwrap().to_string();
    person.send(json!({"type": "attach", "session_id": id}));
    let history = person.until(|e| e["type"] == "history");
    assert_eq!(history["entries"][0]["text"], PROMPT);

    // The turn runs its command for seconds; a correction steers it, and
    // the person leaves.
    person.send(json!({
        "type": "send_input", "session_id": id, "text": CORRECTION, "steer": true
    }));
    drop(person);

    // Someone attaching now reaches the same session, which goes on.
    let mut watcher = Client::connect(&socket);
    assert_eq!(watcher.next()["sessions"][0]["id"], id.as_str());
    watcher.send(json!({"type": "attach", "session_id": id}));
    let steered = watcher.until(|e| session_event(e, "Steered").is_some());
    assert_eq!(
        session_event(&steered, "Steered").unwrap()["text"],
        CORRECTION
    );
    let answer = watcher.until(|e| session_event(e, "TextComplete").is_some());
    assert_eq!(
        session_event(&answer, "TextComplete").unwrap(),
        "Correction taken."
    );
    watcher.until(|e| e["type"] == "session_state" && e["state"] == "completed");

    wait_ok(run);
    assert!(!socket.exists(), "the socket goes with the run");
    assert_marked_as_intervention(&trace);
}

/// The lines a child writes to its standard output, as they come.
fn stdout_lines(child: &mut Child) -> std::sync::mpsc::Receiver<String> {
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    rx
}

/// Reads `lines` until one satisfies `want`, which it returns.
fn line_until(lines: &std::sync::mpsc::Receiver<String>, want: impl Fn(&str) -> bool) -> String {
    loop {
        let line = lines
            .recv_timeout(Duration::from_secs(30))
            .expect("a line in time");
        if want(&line) {
            return line;
        }
    }
}

#[test]
fn sven_attach_sends_a_correction_and_detaches_while_a_follower_streams_the_run() {
    let (dir, socket, trace) = scratch();
    let run = served_run(dir.path(), &socket, &trace);

    let mut follower = sven(dir.path())
        .arg("attach")
        .arg(&socket)
        .arg("--events")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let events = stdout_lines(&mut follower);
    let hello: Value = serde_json::from_str(&line_until(&events, |_| true)).unwrap();
    assert_eq!(hello["type"], "session_list");
    let history = line_until(&events, |l| l.contains("\"type\":\"history\""));
    assert!(history.contains(PROMPT), "{history}");

    // The person's terminal: the conversation so far, then their line sent;
    // the end of their input detaches.
    let mut person = sven(dir.path())
        .arg("attach")
        .arg(&socket)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let shown = stdout_lines(&mut person);
    line_until(&shown, |l| l == format!("user: {PROMPT}"));
    let mut typing = person.stdin.take().unwrap();
    writeln!(typing, "{CORRECTION}").unwrap();
    drop(typing);
    assert!(person.wait().unwrap().success(), "detaching is a clean end");

    // The run goes on: the follower sees the correction taken and answered,
    // then the session's end, and ends with it.
    let steered = line_until(&events, |l| l.contains("\"Steered\""));
    assert!(steered.contains(CORRECTION), "{steered}");
    line_until(&events, |l| l.contains("Correction taken."));
    line_until(&events, |l| l.contains("\"state\":\"completed\""));
    assert!(follower.wait().unwrap().success());

    wait_ok(run);
    assert_marked_as_intervention(&trace);
}
