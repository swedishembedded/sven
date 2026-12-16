// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents that survive the machine they run on
// stopping, without doing anything twice, for its clients. If your team needs
// expertise in crash-safe agent execution then you can procure our services
// by sending an email to info@swedishembedded.com.

//! Spec (SE-CAP-001 AT-084, the local side): a sven run killed outright in
//! the middle of a tool call, then opened again, tells the person what was
//! cut off, answers the cut-off call as interrupted in the conversation the
//! model continues from, and never runs the call again.
//!
//! A headless run with a trajectory (`--trace`, which `--resume` maps onto)
//! is killed with SIGKILL while its shell command runs; the same trajectory
//! is then continued. The command appends one line to a file each time it
//! runs, so a second line would be a repeated side effect; it then waits to
//! be killed with the run (nothing a run starts outlives it). The runs use the
//! scripted mock model.

#![cfg(target_os = "linux")]

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

/// What the scripted model does: `deploy it` runs a command that leaves its
/// mark and then never ends; `what happened` is answered with text.
fn responses(dir: &Path) -> PathBuf {
    let path = dir.join("responses.yaml");
    let marker = marker(dir);
    std::fs::write(
        &path,
        format!(
            "responses:\n  - match_type: contains\n    pattern: \"deploy it\"\n    tool_calls:\n      \
             - id: tc-deploy\n        tool: shell\n        args:\n          shell_command: \
             \"echo $$ > command.pid && echo ran >> {} && exec sleep 600\"\n    after_tool_reply: \"Deployed.\"\n  \
             - match_type: contains\n    pattern: \"what happened\"\n    reply: \"I will check first.\"\n",
            marker.display()
        ),
    )
    .unwrap();
    path
}

fn marker(dir: &Path) -> PathBuf {
    dir.join("deployed.txt")
}

fn trajectory(dir: &Path) -> PathBuf {
    dir.join("session.json")
}

fn sven(dir: &Path, prompt: &str) -> Command {
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        format!(
            "model:\n  provider: mock\n  name: mock\n  mock_responses_file: {}\n",
            responses(dir).display()
        ),
    )
    .unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sven"));
    command
        .arg("--config")
        .arg(config)
        .args(["--headless", "--trace"])
        .arg(trajectory(dir))
        .arg(prompt)
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("TMPDIR", dir)
        .env_remove("SVEN_MODEL")
        .env_remove("SVEN_MODE")
        .env_remove("SVEN_MOCK_RESPONSES")
        .stdin(Stdio::null());
    command
}

/// How long a step of the run may take on a slow, loaded machine. Only a
/// run that never gets there waits this long.
const WITHIN: Duration = Duration::from_secs(120);

/// Waits until `ready` holds, or fails naming `what`.
fn wait_until(what: &str, child: &mut Child, ready: impl Fn() -> bool) {
    let deadline = Instant::now() + WITHIN;
    while !ready() {
        if let Ok(Some(status)) = child.try_wait() {
            panic!("sven ended ({status}) before {what}");
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_run_killed_mid_call_is_reported_interrupted_and_its_call_never_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let record = {
        let mut name = trajectory(dir).into_os_string();
        name.push(".inflight");
        PathBuf::from(name)
    };

    let mut first = sven(dir, "deploy it")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("sven starts");
    wait_until("the command ran", &mut first, || marker(dir).exists());
    wait_until("the call is noted in flight", &mut first, || {
        std::fs::read_to_string(&record).is_ok_and(|r| r.contains("tc-deploy"))
    });
    // The run and every process of it at once, as a crash or a power loss
    // stops them: nothing of it gets to note the call's end.
    let group = i32::try_from(first.id()).unwrap();
    // SAFETY: a plain signal to the process group this test started.
    unsafe { libc::kill(-group, libc::SIGKILL) };
    first.wait().unwrap();
    // The command's own process, should it have left the group.
    if let Some(pid) = std::fs::read_to_string(dir.join("command.pid"))
        .ok()
        .and_then(|p| p.trim().parse::<i32>().ok())
    {
        // SAFETY: a plain signal to the command this test's run started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }

    let second: Output = sven(dir, "what happened").output().unwrap();
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(second.status.success(), "{stderr}");
    assert!(
        stderr.contains("interrupted") && stderr.contains("shell"),
        "the person is told which call may have taken effect: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(marker(dir)).unwrap(),
        "ran\n",
        "the cut-off command never ran again"
    );
    let kept = std::fs::read_to_string(trajectory(dir)).unwrap();
    assert!(
        kept.contains("tc-deploy") && kept.contains("may or may not have taken effect"),
        "the conversation answers the cut-off call as interrupted: {kept}"
    );
    assert!(kept.contains("I will check first."), "{kept}");
    assert!(!record.exists(), "the record is taken once");
}
