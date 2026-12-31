// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven harness run` under interruption: a stop that can be
//! caught leaves a checkpoint, a kill that cannot be caught loses at most the
//! item in flight, and a long step reports what it is doing as it goes.
//!
//! The specs: a SIGTERM during a model call suspends the run and `resume`
//! completes it; a SIGKILL during a sweep leaves the checkpoint of the last
//! completed item and resuming does not repeat it; tool calls and step starts
//! are on stderr while the step is still running.
//!
//! Swedish Embedded AB implements governed autonomous coding workflows for
//! its clients. If your team needs expertise in letting agents change real
//! repositories under verifiable control then you can procure our services
//! by sending an email to info@swedishembedded.com.

// Every spec here stops a run with a Unix signal.
#![cfg(unix)]

mod harness_support;

use std::path::{Path, PathBuf};
use std::process::Command;

use harness_support::{code, report, run, serve, setup, stderr, write, Turn, KEY};
use serde_json::json;

fn coding_resume() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harness/coding-resume")
}

#[test]
fn a_terminated_coding_run_leaves_a_checkpoint_that_resume_completes() {
    use std::process::Stdio;

    let setup = setup();
    let stalled = serve(vec![Turn::Stall]);
    let checkpoint = setup.out("checkpoint.json");
    let child = setup
        .subcommand("run", &coding_resume(), &stalled)
        .args(["--approvals", "auto", "--checkpoint-out"])
        .arg(&checkpoint)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sven starts");

    // The model call is in flight once the request has reached the
    // (stalled) server.
    while stalled.seen.lock().unwrap().requests == 0 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let status = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success());
    let out = child.wait_with_output().expect("sven exits");
    assert_eq!(
        code(&out),
        3,
        "a terminated run is suspended: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(report(&out)["status"], "suspended");
    assert!(checkpoint.is_file(), "the signal left a checkpoint");
    assert!(!setup.repo.path().join("notes.txt").exists());

    // Resume under a model that now answers.
    let answering = serve(vec![
        Turn::Calls(vec![write("notes.txt", "hello")]),
        Turn::Text("done"),
    ]);
    let out = run(setup
        .subcommand("resume", &coding_resume(), &answering)
        .args(["--approvals", "auto", "--checkpoint"])
        .arg(&checkpoint));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(report(&out)["output"], json!({"status": "written"}));
    assert_eq!(
        std::fs::read_to_string(setup.repo.path().join("notes.txt")).unwrap(),
        "hello"
    );
}

#[test]
fn tool_calls_are_reported_while_the_next_model_turn_is_still_running() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let setup = setup();
    // The second model turn never answers, so only a live report can show
    // the first turn's tool call.
    let server = serve(vec![
        Turn::Calls(vec![write("notes.txt", "hello")]),
        Turn::Stall,
    ]);
    let mut child = setup
        .subcommand("run", &coding_resume(), &server)
        .args(["--approvals", "auto"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sven starts");
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut seen = String::new();
    let mut line = String::new();
    while !seen.contains("\"tool_finished\"") {
        line.clear();
        if stderr.read_line(&mut line).unwrap() == 0 {
            break;
        }
        seen.push_str(&line);
    }
    child.kill().expect("sven is still running");
    child.wait().unwrap();
    assert!(
        seen.contains("\"tool_started\"") && seen.contains("write_file"),
        "the call was reported as it began: {seen}"
    );
    assert!(
        seen.contains("\"tool_finished\"") && seen.contains("\"error\":false"),
        "and as it ended: {seen}"
    );
    assert!(!seen.contains(KEY), "no report carries the key: {seen}");
}

/// A run served on `--control-socket` takes a person's correction while
/// its agent works: the agent's next model request reads it, the step does
/// not end on the answer it gave before, and the recording keeps it.
#[test]
fn a_correction_sent_to_the_control_socket_steers_the_running_agent() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::process::Stdio;

    const CORRECTION: &str = "correction: write hej, not hello";
    let setup = setup();
    let server = serve(vec![
        Turn::Slow("done", std::time::Duration::from_secs(2)),
        Turn::Text("done, corrected"),
    ]);
    let socket = setup.out("run.sock");
    let recording = setup.out("recording.json");
    let child = setup
        .subcommand("run", &coding_resume(), &server)
        .args(["--approvals", "auto", "--control-socket"])
        .arg(&socket)
        .arg("--record")
        .arg(&recording)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sven starts");
    while server.seen.lock().unwrap().requests == 0 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let stream = UnixStream::connect(&socket).expect("the run serves its socket");
    let mut lines = BufReader::new(stream.try_clone().unwrap());
    let mut hello = String::new();
    lines.read_line(&mut hello).unwrap();
    let hello: serde_json::Value = serde_json::from_str(&hello).unwrap();
    assert_eq!(hello["sessions"][0]["state"], "running", "{hello}");
    let id = hello["sessions"][0]["id"].as_str().unwrap().to_string();
    let mut write_half = stream;
    writeln!(
        write_half,
        "{}",
        json!({"type": "send_input", "session_id": id, "text": CORRECTION, "steer": true})
    )
    .unwrap();

    let out = child.wait_with_output().expect("sven exits");
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let seen = server.seen.lock().unwrap();
    assert_eq!(seen.requests, 2, "the step was asked again");
    assert!(seen.bodies[1].contains(CORRECTION), "{}", seen.bodies[1]);
    assert!(
        std::fs::read_to_string(&recording)
            .unwrap()
            .contains(CORRECTION),
        "the recording keeps the correction"
    );
    assert!(!socket.exists(), "the socket goes with the run");
}

fn coding_sweep() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harness/coding-sweep")
}

const SWEEP_INPUT: &str = r#"{"modules": [{"name": "a"}, {"name": "b"}]}"#;

/// A run that is killed without a chance to react (SIGKILL, an OOM kill)
/// leaves the checkpoint of its last completed item, and resuming it does
/// not work on that item again.
#[test]
fn a_killed_sweep_resumes_at_the_item_it_was_on() {
    use std::process::Stdio;

    let setup = setup();
    // Item a: write, then conclude. Item b: write, then the model stalls.
    let stalled = serve(vec![
        Turn::Calls(vec![write("a.txt", "ok")]),
        Turn::Text("done a"),
        Turn::Calls(vec![write("b.txt", "ok")]),
        Turn::Stall,
    ]);
    let checkpoint = setup.out("checkpoint.json");
    let mut child = setup
        .subcommand("run", &coding_sweep(), &stalled)
        .args([
            "--approvals",
            "auto",
            "--input",
            SWEEP_INPUT,
            "--checkpoint-out",
        ])
        .arg(&checkpoint)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sven starts");
    while stalled.seen.lock().unwrap().requests < 4 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().expect("sven is still running");
    child.wait().unwrap();

    // Item a's checkpoint was kept before item b's first model call went
    // out, so by the time item b is stalled it is whole and nothing of it
    // is still being written.
    assert!(checkpoint.is_file(), "the completed item left a checkpoint");
    let writing: Vec<_> = std::fs::read_dir(checkpoint.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".checkpoint.json.tmp-"))
        .collect();
    assert!(
        writing.is_empty(),
        "no half-written file is left behind: {writing:?}"
    );
    let out = run(Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(setup.scratch.path())
        .env("HOME", setup.scratch.path())
        .args(["harness", "status"])
        .arg(coding_sweep())
        .arg("--checkpoint")
        .arg(&checkpoint)
        .arg("--json"));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    let status = report(&out);
    assert_eq!(status["loops"][0]["completed"], 1, "{status}");
    assert_eq!(status["loops"][0]["total"], 2, "{status}");

    // Resume under a model that now answers: only item b is worked on.
    let answering = serve(vec![Turn::Text("done b")]);
    let out = run(setup
        .subcommand("resume", &coding_sweep(), &answering)
        .args(["--approvals", "auto", "--checkpoint"])
        .arg(&checkpoint)
        .arg("--checkpoint-out")
        .arg(&checkpoint));
    assert_eq!(code(&out), 0, "{}", stderr(&out));
    assert_eq!(
        answering.seen.lock().unwrap().requests,
        1,
        "item a was not worked on again"
    );
    assert!(
        !checkpoint.exists(),
        "a finished run leaves no checkpoint offering to resume it"
    );
}

/// A run killed in the middle of a sweep has already written the trace
/// records so far and the conversations of the items it finished.
#[test]
fn a_killed_sweep_leaves_its_trace_and_the_finished_items_conversations() {
    use std::process::Stdio;

    let setup = setup();
    let stalled = serve(vec![
        Turn::Calls(vec![write("a.txt", "ok")]),
        Turn::Text("done a"),
        Turn::Calls(vec![write("b.txt", "ok")]),
        Turn::Stall,
    ]);
    let (trace, conversations) = (setup.out("trace.jsonl"), setup.out("conversations.jsonl"));
    let mut child = setup
        .subcommand("run", &coding_sweep(), &stalled)
        .args([
            "--approvals",
            "auto",
            "--quiet",
            "--input",
            SWEEP_INPUT,
            "--trace",
        ])
        .arg(&trace)
        .arg("--conversations")
        .arg(&conversations)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sven starts");
    // Item b is in flight once its second request has arrived. Item a's
    // conversation and its record in the trace are written by tasks of their
    // own when it finished, so each is waited for. Only a run that never gets
    // there waits the whole time.
    let written = |path: &std::path::Path, what: &str| {
        std::fs::read_to_string(path).is_ok_and(|text| text.contains(what))
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while (stalled.seen.lock().unwrap().requests < 4
        || !written(&conversations, "notes#0")
        || !written(&trace, "item_completed"))
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().expect("sven is still running");
    child.wait().unwrap();

    let conversations =
        sven_sdk::read_conversations(&conversations).expect("item a's conversation");
    assert_eq!(conversations[0].name, "notes#0");
    assert_eq!(
        conversations[0].trajectory.extra.as_ref().unwrap()["harness"]["conversation"],
        "notes#0"
    );
    let trace = std::fs::read_to_string(&trace).expect("the trace so far");
    assert!(
        trace.lines().any(|l| l.contains("item_completed")),
        "the finished item is in the trace: {trace}"
    );
}

/// A step is reported when it begins, not when it ends: with the model
/// stalled on its first turn, the step's start is already on stderr.
#[test]
fn a_step_is_reported_as_started_while_its_model_turn_is_still_running() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    let setup = setup();
    let stalled = serve(vec![Turn::Stall]);
    let mut child = setup
        .subcommand("run", &coding_resume(), &stalled)
        .args(["--approvals", "auto"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sven starts");
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    let mut started = false;
    while stderr.read_line(&mut line).unwrap() > 0 {
        if line.contains("\"step_started\"") && line.contains("\"work\"") {
            started = true;
            break;
        }
        line.clear();
    }
    child.kill().expect("sven is still running");
    child.wait().unwrap();
    assert!(started, "the work step's start was reported while it ran");
}
