// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent hosts that survive the machine they
// run on stopping, without doing anything twice, for its clients. If your
// team needs expertise in crash-safe agent execution then you can procure
// our services by sending an email to info@swedishembedded.com.
#![cfg(target_os = "linux")]
//! Spec (SE-CAP-001 SVEN-045, SVEN-046): a `sven rc` host killed outright
//! while a session's actor is in the middle of a tool call, then started
//! again and told to open the same session, reports what was cut off and
//! never runs the call again.
//!
//! The real `sven` binary is the host, signed in to the scripted server of
//! the capacity self-test (`self_test/support.rs`), whose model API answers
//! as the test scripts it. The scripted model's one tool call is a shell command that
//! appends a line to a file each time it runs and then never ends, so the
//! actor is held in the call by the call itself, not by a clock; a second
//! line would be a repeated side effect. The host's whole process group is
//! killed with SIGKILL, the host started again with the same home, and the
//! server opens the session again, as it does for a host it finds restarted.
//! Every wait is for a fact the server or the file system shows.

#[path = "self_test/support.rs"]
mod support;

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use support::{ModelReply, Server};
use sven_control::activity::{ActivityKind, Operation, Outcome};
use sven_control::{ControlCommand, ControlEvent};
use sven_vocab::SessionEvent;
use uuid::Uuid;

/// How long a step may take on a slow, loaded machine: only a run that never
/// gets there waits this long.
const WITHIN: Duration = Duration::from_secs(120);

/// The token the scripted server trades the host's start credential for.
const TOKEN: &str = "tok-cred-recovery";

/// Where the command leaves its mark: in the working directory, the one
/// place the confined host and its tools may write besides its home.
fn marker(dir: &Path) -> PathBuf {
    dir.join("work").join("deployed.txt")
}

/// A `sven rc` host of the scripted server, in its own process group, with
/// `dir` as its home and working directory.
fn start_host(server: &Server, dir: &Path) -> std::process::Child {
    let login = dir.join("login.yaml");
    std::fs::write(
        &login,
        format!("server: {}\nstart_credential: cred-recovery\n", server.base),
    )
    .unwrap();
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let sven = Path::new(env!("CARGO_BIN_EXE_sven-capacity-clients")).with_file_name("sven");
    assert!(
        sven.is_file(),
        "{} is missing: build sven first (make build)",
        sven.display()
    );
    let log = std::fs::File::options()
        .create(true)
        .append(true)
        .open(dir.join("host.log"))
        .unwrap();
    // The confined host keeps its sessions under its home: that is the one
    // path besides the working directory it is let write.
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::process::Command::new(sven)
        .args(["rc", "--login-file"])
        .arg(&login)
        .arg("--working-dir")
        .arg(&work)
        .arg("--allow-path")
        .arg(&home)
        .current_dir(&work)
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_STATE_HOME")
        .env_remove("XDG_CACHE_HOME")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .process_group(0)
        .spawn()
        .expect("sven starts")
}

/// Stops the host and everything it started at once, as a crash or a power
/// loss does: nothing of it gets to note a call's end.
fn kill_outright(host: &mut std::process::Child, dir: &Path) {
    let group = i32::try_from(host.id()).unwrap();
    // SAFETY: a plain signal to the process group this test started.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    host.wait().unwrap();
    // The command's own process, should it have left the group.
    if let Some(pid) = std::fs::read_to_string(dir.join("work").join("command.pid"))
        .ok()
        .and_then(|p| p.trim().parse::<i32>().ok())
    {
        // SAFETY: a plain signal to the command this test's host started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
}

/// Returns once `path` exists.
async fn exists(path: &Path) {
    tokio::time::timeout(WITHIN, async {
        while !path.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} never appeared", path.display()));
}

/// Returns once `done` holds of the server's facts; a run that never gets
/// there says what the host last said.
async fn until(server: &Server, dir: &Path, what: &str, done: impl FnMut(&Server) -> bool) {
    tokio::time::timeout(WITHIN, server.until(done))
        .await
        .unwrap_or_else(|_| {
            let said = std::fs::read_to_string(dir.join("host.log")).unwrap_or_default();
            let tail: Vec<&str> = said.lines().rev().take(15).collect();
            let seen: Vec<String> = server
                .events()
                .iter()
                .map(|e| format!("{e:?}").chars().take(160).collect())
                .collect();
            panic!("never: {what}; the host said: {tail:#?}; the server saw: {seen:#?}")
        });
}

fn command(server: &Server, command: ControlCommand) {
    server.send(TOKEN, command);
}

fn new_session(id: Uuid) -> ControlCommand {
    ControlCommand::NewSession {
        id,
        working_dir: None,
        history: Vec::new(),
        replace_history: false,
        reply_language: None,
    }
}

fn input(session: Uuid, text: &str) -> ControlCommand {
    ControlCommand::SendInput {
        invoke: None,
        session_id: session,
        text: text.to_string(),
        answer_id: Some("answer-1".to_string()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        author: None,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        traceparent: None,
        tracestate: None,
    }
}

#[tokio::test]
async fn a_host_killed_mid_call_reports_it_interrupted_and_never_runs_the_call_again() {
    let server = Server::start().await;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let session = Uuid::new_v4();
    // `deploy it` runs a command that leaves its mark and then never ends;
    // the continuation of an interrupted answer is answered with text.
    server.model_says(
        "deploy it",
        ModelReply::ToolCall {
            id: "tc-deploy".into(),
            name: "shell".into(),
            arguments: serde_json::json!({"shell_command": format!(
                "echo $$ > command.pid && echo ran >> {} && exec sleep 600",
                marker(dir).display()
            )}),
        },
    );
    server.model_says(
        "Continue from where it stopped",
        ModelReply::Text("I will check first.".into()),
    );

    // The first host: the session's actor is held in the shell call.
    let mut host = start_host(&server, dir);
    until(&server, dir, "the host attached", |s| s.attaches() == 1).await;
    command(&server, new_session(session));
    command(
        &server,
        ControlCommand::SetModel {
            session_id: session,
            model: "mock".into(),
        },
    );
    command(&server, input(session, "deploy it"));
    until(&server, dir, "the call started", |s| {
        s.events().iter().any(|event| {
            matches!(event, ControlEvent::Session { session_id, event: SessionEvent::ToolCallStarted(call), .. }
                if *session_id == session && call.id == "tc-deploy")
        })
    })
    .await;
    // A server-relayed host asks before it runs a shell command.
    until(&server, dir, "the call asked to run", |s| {
        s.events().iter().any(|event| {
            matches!(event, ControlEvent::ToolNeedsApproval { call_id, .. } if call_id == "tc-deploy")
        })
    })
    .await;
    command(
        &server,
        ControlCommand::ApproveTool {
            session_id: session,
            call_id: "tc-deploy".into(),
        },
    );
    exists(&marker(dir)).await;
    kill_outright(&mut host, dir);
    assert_eq!(std::fs::read_to_string(marker(dir)).unwrap(), "ran\n");

    // The second host opens the session again, as the server does for a
    // host it finds restarted, and is asked for the answer it was cut off in.
    server.forget_commands(TOKEN);
    let mut host = start_host(&server, dir);
    until(&server, dir, "the host attached again", |s| {
        s.attaches() == 2
    })
    .await;
    command(&server, new_session(session));
    command(
        &server,
        ControlCommand::SetModel {
            session_id: session,
            model: "mock".into(),
        },
    );
    command(&server, input(session, "deploy it"));
    server.turn_completed(session).await;

    let events = server.events();
    let interrupted: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ControlEvent::Activity(activity)
                if activity.kind == ActivityKind::Interrupted && activity.session_id == session =>
            {
                Some(activity)
            }
            _ => None,
        })
        .collect();
    let model = interrupted
        .iter()
        .find(|a| a.operation == Some(Operation::ModelRequest))
        .expect("the cut-off answer is reported interrupted");
    assert_eq!(
        model.resumable,
        Some(true),
        "a model request may be repeated"
    );
    let tool = interrupted
        .iter()
        .find(|a| a.operation == Some(Operation::Tool))
        .expect("the cut-off call is reported interrupted");
    assert_eq!(tool.resumable, Some(false), "a shell command may not");
    assert_eq!(tool.outcome, Some(Outcome::Interrupted));

    assert!(
        events.iter().any(|event| matches!(event,
            ControlEvent::Session { session_id, event: SessionEvent::Warning(text), .. }
                if *session_id == session && text.contains("may or may not have taken effect"))),
        "the person is told which calls may have taken effect"
    );
    assert!(
        events.iter().any(|event| matches!(event,
            ControlEvent::Session { session_id, event: SessionEvent::TextComplete(text), .. }
                if *session_id == session && text.contains("I will check first."))),
        "the answer was continued, not started over"
    );
    assert_eq!(
        std::fs::read_to_string(marker(dir)).unwrap(),
        "ran\n",
        "the cut-off command never ran again"
    );
    kill_outright(&mut host, dir);
}
