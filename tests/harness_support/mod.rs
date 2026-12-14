// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Shared by the production-run specs: a loopback chat-completions server that
//! plays a script, a disposable copy of the sample repository, and the helpers
//! that run the real binary against them. Each spec file uses a different part,
//! so unused items are expected here.
//!
//! Swedish Embedded AB implements governed autonomous coding workflows for
//! its clients. If your team needs expertise in letting agents change real
//! repositories under verifiable control then you can procure our services
//! by sending an email to info@swedishembedded.com.
#![allow(dead_code)]

pub mod cli;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sven_test_support::http::{Bound, Request, Response};

pub const KEY: &str = "sk-test-5f0c9d7e-not-a-real-key";
pub const MODEL: &str = "openai/scripted-coder";

pub fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harness/c-repair")
}

/// What the model server saw of the run.
#[derive(Default)]
pub struct Seen {
    pub authorization: Vec<String>,
    pub requests: usize,
    /// The `model` each chat request named, in order.
    pub models: Vec<String>,
    /// The body of each chat request, in order.
    pub bodies: Vec<String>,
}

/// A loopback chat-completions server that answers its n-th request with the
/// n-th scripted turn: a list of tool calls `(name, arguments)`, or a text.
pub struct Server {
    pub base: String,
    pub seen: Arc<Mutex<Seen>>,
    _http: sven_test_support::http::Server,
}

pub enum Turn {
    /// Holds the connection open without answering until the test ends.
    Stall,
    Calls(Vec<(&'static str, Value)>),
    Text(&'static str),
    /// Answers the text after holding the request for this long.
    Slow(&'static str, std::time::Duration),
}

pub fn serve(script: Vec<Turn>) -> Server {
    serve_on(Bound::new(), script)
}

/// [`serve`] on a port the caller took, so it is known before the script is
/// written.
pub fn serve_on(bound: Bound, script: Vec<Turn>) -> Server {
    let base = format!("{}/v1", bound.url());
    let seen = Arc::new(Mutex::new(Seen::default()));
    let next = AtomicUsize::new(0);
    let log = Arc::clone(&seen);
    let http = bound.serve(move |request| answer(request, &script, &next, &log));
    Server {
        base,
        seen,
        _http: http,
    }
}

fn answer(request: &Request, script: &[Turn], next: &AtomicUsize, log: &Mutex<Seen>) -> Response {
    if !request
        .request_line()
        .starts_with("POST /v1/chat/completions")
    {
        return Response::json(404, "{}");
    }
    {
        let mut seen = log.lock().unwrap();
        seen.requests += 1;
        seen.bodies.push(request.body_text());
        if let Some(model) = serde_json::from_slice::<Value>(&request.body)
            .ok()
            .and_then(|b| b["model"].as_str().map(str::to_string))
        {
            seen.models.push(model);
        }
        if let Some(auth) = request.header("authorization") {
            seen.authorization.push(auth.to_string());
        }
    }
    let n = next.fetch_add(1, Ordering::SeqCst);
    match script.get(n) {
        Some(Turn::Stall) => return Response::silent(),
        Some(Turn::Slow(_, hold)) => std::thread::sleep(*hold),
        _ => {}
    }
    let mut events = Vec::new();
    match script.get(n) {
        Some(Turn::Calls(calls)) => {
            for (index, (name, args)) in calls.iter().enumerate() {
                events.push(json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
                    "index": index, "id": format!("call-{n}-{index}"), "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}}]}}]}));
            }
            events.push(
                json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
            );
        }
        other => {
            let text = match other {
                Some(Turn::Text(text) | Turn::Slow(text, _)) => (*text).to_string(),
                _ => "the script has no more turns".to_string(),
            };
            events.push(json!({"choices": [{"index": 0, "delta": {"content": text}}]}));
            events.push(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}));
        }
    }
    let mut body: String = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect();
    body.push_str("data: [DONE]\n\n");
    Response::sse(body)
}

/// A fresh copy of the sample's repository in a tempdir, and a scratch
/// directory outside it that holds the key file and the run's output files.
pub struct Setup {
    pub repo: tempfile::TempDir,
    pub scratch: tempfile::TempDir,
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).unwrap();
        }
    }
}

pub fn setup() -> Setup {
    let repo = tempfile::tempdir().unwrap();
    copy_dir(&sample().join("repo"), repo.path());
    Setup {
        repo,
        scratch: tempfile::tempdir().unwrap(),
    }
}

impl Setup {
    pub fn key_file(&self) -> PathBuf {
        let file = self.scratch.path().join("keys.json");
        std::fs::write(&file, json!({"openai": KEY}).to_string()).unwrap();
        file
    }

    pub fn out(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// `sven harness run` of the sample as a coding run on the repo.
    pub fn command(&self, server: &Server) -> Command {
        self.subcommand("run", &sample(), server)
    }

    /// `sven harness <subcommand> <harness>` as a coding run on the repo,
    /// suspended by the 120 s deadline when it has not ended by then.
    pub fn subcommand(&self, subcommand: &str, harness: &Path, server: &Server) -> Command {
        self.subcommand_for(subcommand, harness, server, 120)
    }

    /// As [`Setup::subcommand`], with a deadline of `seconds`.
    pub fn subcommand_for(
        &self,
        subcommand: &str,
        harness: &Path,
        server: &Server,
        seconds: u64,
    ) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_sven"));
        cmd.current_dir(self.scratch.path())
            .env("HOME", self.scratch.path())
            .env("XDG_CONFIG_HOME", self.scratch.path())
            // A run's default scratchpad is made under the temporary
            // directory; here that is the scratch directory, removed with it.
            .env("TMPDIR", self.scratch.path())
            .env_remove("SVEN_MODEL")
            .args(["harness", subcommand])
            .arg(harness)
            .arg("--workspace")
            .arg(self.repo.path())
            .args([
                "--model",
                MODEL,
                "--model-endpoint",
                &server.base,
                "--api-key-file",
            ])
            .arg(self.key_file())
            .args(["--json", "--timeout", &seconds.to_string()]);
        cmd
    }
}

/// Runs `harness` against a model that never answers, with a one second
/// deadline: the run is suspended in its first model turn, and the returned
/// checkpoint is the file it left.
#[cfg(unix)]
pub fn suspended_checkpoint(setup: &Setup, harness: &Path, input: &str) -> PathBuf {
    let stalled = serve(vec![Turn::Stall]);
    let checkpoint = setup.out("checkpoint.json");
    let out = run(setup
        .subcommand_for("run", harness, &stalled, 1)
        .args(["--approvals", "auto", "--input", input, "--checkpoint-out"])
        .arg(&checkpoint));
    assert_eq!(code(&out), 3, "{}", stderr(&out));
    assert!(checkpoint.is_file(), "the deadline left a checkpoint");
    checkpoint
}

pub fn run(cmd: &mut Command) -> Output {
    cmd.output().expect("the sven binary runs")
}

pub fn code(out: &Output) -> i32 {
    out.status.code().expect("exited normally")
}

pub fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

pub fn report(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is pure JSON ({e}): {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            stderr(out)
        )
    })
}

pub fn write(path: &str, text: &str) -> (&'static str, Value) {
    ("write_file", json!({"path": path, "text": text}))
}

pub fn shell(command: &str) -> (&'static str, Value) {
    ("shell", json!({"shell_command": command}))
}
