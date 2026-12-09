// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents that can never outlive the session
// that started them for its clients. If your team needs expertise in process
// containment for autonomous agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec: nothing an agent starts outlives the session that started it.
//!
//! Every process a sven run starts, however it detaches (`nohup`, `setsid`,
//! a double fork), ends when the run ends: when it exits, when it is told
//! to terminate, and when it is killed outright. Linux, where the kernel
//! keeps such a process in the run's tree (`sven_tools_exec::lineage`).

#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// A mock model that answers `prompt` by running `command` in the shell.
fn responses(dir: &Path, prompt: &str, command: &str) -> PathBuf {
    let path = dir.join("responses.yaml");
    let command = command.replace('\\', "\\\\").replace('"', "\\\"");
    std::fs::write(
        &path,
        format!(
            "responses:\n  - match_type: contains\n    pattern: \"{prompt}\"\n    tool_calls:\n      - id: tc-1\n        tool: shell\n        args:\n          shell_command: \"{command}\"\n    after_tool_reply: \"Done.\"\n"
        ),
    )
    .unwrap();
    path
}

/// Starts a headless mock run of `prompt` in `dir`.
fn run(dir: &Path, prompt: &str, command: &str) -> Child {
    let responses = responses(dir, prompt, command);
    Command::new(env!("CARGO_BIN_EXE_sven"))
        .args(["--headless", "--model", "mock", prompt])
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("SVEN_MOCK_RESPONSES", &responses)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("sven starts")
}

/// The pid a command wrote to `file`, once it has.
fn pid_in(file: &Path) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(pid) = std::fs::read_to_string(file)
            .ok()
            .and_then(|s| s.trim().parse().ok())
        {
            return pid;
        }
        assert!(
            Instant::now() < deadline,
            "the command never wrote {file:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Whether `pid` is a live process (not a zombie).
fn alive(pid: i32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat
            .rsplit_once(") ")
            .is_some_and(|(_, rest)| !rest.starts_with('Z')),
        Err(_) => false,
    }
}

/// How long a process left behind may take to end. Every process these
/// tests start would otherwise run for five minutes, so the bound tells one
/// that is ending from one left running, however loaded the host.
const ENDS_WITHIN: Duration = Duration::from_secs(60);

/// Whether `pid` ends within [`ENDS_WITHIN`].
fn gone_within(pid: i32) -> bool {
    let deadline = Instant::now() + ENDS_WITHIN;
    while Instant::now() < deadline {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    !alive(pid)
}

/// Kills whatever is left at `pid`, so a failing test leaves nothing behind.
fn reap(pid: i32) {
    // SAFETY: a plain signal to a process this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// Waits until the run has printed its tool call (the command is running).
fn wait_for_call(child: &mut Child) {
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert!(stderr.read_line(&mut line).unwrap() > 0, "sven ended early");
        if line.contains("[sven:tool:call]") {
            break;
        }
    }
    // Keep reading so the run never blocks on a full pipe.
    std::thread::spawn(move || {
        let mut sink = String::new();
        while stderr.read_line(&mut sink).unwrap_or(0) > 0 {
            sink.clear();
        }
    });
}

/// The agent process of the run started as `pid`: a child of it that is
/// sven, when it keeps one, else `pid` itself.
fn agent_of(pid: i32) -> i32 {
    let children =
        std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    children
        .split_whitespace()
        .filter_map(|c| c.parse::<i32>().ok())
        .find(|c| {
            std::fs::read_to_string(format!("/proc/{c}/comm"))
                .is_ok_and(|comm| comm.trim() == "sven")
        })
        .unwrap_or(pid)
}

#[test]
fn a_detached_process_ends_when_the_run_ends() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("daemon.pid");
    let mut child = run(
        dir.path(),
        "leave a daemon",
        &format!(
            "nohup sh -c 'echo $$ > {}; exec sleep 300' >/dev/null 2>&1 &",
            pidfile.display()
        ),
    );
    let daemon = pid_in(&pidfile);
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}");
    let gone = gone_within(daemon);
    reap(daemon);
    assert!(gone, "the detached process outlived the run");
}

#[test]
fn a_new_session_started_in_the_background_ends_when_the_run_is_terminated() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("session.pid");
    let mut child = run(
        dir.path(),
        "start a session leader",
        &format!(
            "setsid sh -c 'echo $$ > {}; exec sleep 300' >/dev/null 2>&1 < /dev/null & sleep 60",
            pidfile.display()
        ),
    );
    wait_for_call(&mut child);
    let leader = pid_in(&pidfile);
    // SAFETY: a plain signal to the process this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    child.wait().unwrap();
    let gone = gone_within(leader);
    reap(leader);
    assert!(gone, "the new session outlived the terminated run");
}

#[test]
fn a_running_command_ends_when_the_run_is_killed_outright() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("command.pid");
    let mut child = run(
        dir.path(),
        "run a slow command",
        &format!("sh -c 'echo $$ > {}; exec sleep 300'", pidfile.display()),
    );
    wait_for_call(&mut child);
    let command = pid_in(&pidfile);
    child.kill().unwrap();
    child.wait().unwrap();
    let gone = gone_within(command);
    reap(command);
    assert!(gone, "the command outlived the killed run");
}

#[test]
fn the_agent_killed_outright_takes_its_commands_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("command.pid");
    let mut child = run(
        dir.path(),
        "run a slow command",
        &format!("sh -c 'echo $$ > {}; exec sleep 300'", pidfile.display()),
    );
    wait_for_call(&mut child);
    let command = pid_in(&pidfile);
    // The agent itself: the process started, or the sven it keeps.
    let agent = agent_of(child.id() as i32);
    reap(agent);
    let gone = gone_within(command);
    reap(command);
    let status = child.wait().unwrap();
    assert!(gone, "the command outlived its killed agent");
    assert!(
        !status.success(),
        "a run whose agent was killed fails: {status:?}"
    );
}

#[test]
fn a_sub_agents_command_ends_when_its_root_is_killed_outright() {
    let dir = tempfile::tempdir().unwrap();
    let pidfile = dir.path().join("grandchild.pid");
    let responses = dir.path().join("responses.yaml");
    std::fs::write(
        &responses,
        format!(
            "responses:\n  - match_type: contains\n    pattern: \"delegate the slow work\"\n    tool_calls:\n      - id: tc-task\n        tool: task\n        args:\n          prompt: \"do the slow work\"\n          model: \"mock\"\n    after_tool_reply: \"Delegated.\"\n  - match_type: contains\n    pattern: \"do the slow work\"\n    tool_calls:\n      - id: tc-slow\n        tool: shell\n        args:\n          shell_command: \"sh -c 'echo $$ > {}; exec sleep 300'\"\n    after_tool_reply: \"Done.\"\n",
            pidfile.display()
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_sven"))
        .args(["--headless", "--model", "mock", "delegate the slow work"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .env("XDG_RUNTIME_DIR", dir.path())
        .env("SVEN_MOCK_RESPONSES", &responses)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sven starts");
    let command = pid_in(&pidfile);
    child.kill().unwrap();
    child.wait().unwrap();
    let gone = gone_within(command);
    reap(command);
    assert!(gone, "the sub-agent's command outlived the killed root");
}

/// The keeper is the process a caller started, so a signal sent to it alone
/// (`kill -INT <pid>`, not a terminal's Ctrl-C, which the whole group gets)
/// reaches the agent, which ends as it always did.
#[test]
fn an_interrupt_sent_to_the_run_reaches_the_agent() {
    for signal in [libc::SIGINT, libc::SIGTERM] {
        let dir = tempfile::tempdir().unwrap();
        let mut child = run(dir.path(), "run a slow command", "sleep 60");
        wait_for_call(&mut child);
        // SAFETY: a plain signal to the process this test started.
        unsafe { libc::kill(child.id() as i32, signal) };
        let deadline = Instant::now() + Duration::from_secs(10);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() > deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        if status.is_none() {
            child.kill().ok();
            child.wait().ok();
        }
        assert!(
            status.is_some(),
            "signal {signal} sent to the run did not end it"
        );
    }
}
