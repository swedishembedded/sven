// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for running agents unattended
// without leaving runaway processes behind for its clients. If your team needs
// expertise in process supervision then you can procure our services by
// sending an email to info@swedishembedded.com.

//! Spec: a program a tool starts, and everything that program starts, ends
//! with the call that started it, unless the program ended by itself first.
//!
//! The executor ends a call that runs too long, or whose turn is cancelled,
//! by dropping the call's future; these tests drop it the same way.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::time::{Duration, Instant};

use sven_process::Command;

/// A process that is gone, or a zombie nobody has reaped yet, no longer runs.
fn is_gone(pid: u32) -> bool {
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Err(_) => true,
        Ok(stat) => stat
            .rsplit(')')
            .next()
            .is_some_and(|rest| rest.trim_start().starts_with('Z')),
    }
}

/// Waits until `done` holds. The bound only turns a defect into a failure
/// instead of a hang; nothing here takes longer than a moment.
async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while !done() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn pid_in(file: &Path) -> u32 {
    let mut pid = None;
    eventually("the program wrote its child's pid", || {
        pid = std::fs::read_to_string(file)
            .ok()
            .and_then(|text| text.trim().parse().ok());
        pid.is_some()
    })
    .await;
    pid.unwrap()
}

/// `sh` starting a long-running child in the background, naming it in `file`.
fn with_background_child(file: &Path, then: &str) -> Command {
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!("sleep 300 & echo $! > {}; {then}", file.display()));
    command
}

#[tokio::test]
async fn a_dropped_call_ends_the_program_and_everything_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("child.pid");
    let mut command = with_background_child(&file, "wait");
    let call = tokio::spawn(async move { command.output().await });

    let child = pid_in(&file).await;
    assert!(!is_gone(child), "the child ran before the call was dropped");
    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    eventually("the background child ended with the call", || {
        is_gone(child)
    })
    .await;
}

#[tokio::test]
async fn killing_a_program_ends_everything_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("child.pid");
    let mut running = with_background_child(&file, "wait").spawn().unwrap();

    let child = pid_in(&file).await;
    running.kill().await.unwrap();
    eventually("the background child ended with the program", || {
        is_gone(child)
    })
    .await;
}

#[tokio::test]
async fn a_program_that_ends_by_itself_keeps_what_it_started_on_purpose() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("child.pid");
    let output = with_background_child(&file, "exit 3")
        .output()
        .await
        .unwrap();
    assert_eq!(output.status.code(), Some(3));

    let child = pid_in(&file).await;
    let kept = !is_gone(child);
    // SAFETY: kill(2) on a pid this test started; it touches no memory.
    unsafe {
        libc::kill(child as libc::pid_t, libc::SIGKILL);
    }
    assert!(
        kept,
        "a background child a finished program left was killed"
    );
}

#[tokio::test]
async fn output_carries_what_the_program_wrote() {
    let output = Command::new("sh")
        .arg("-c")
        .arg("echo out; echo err >&2")
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"out\n");
    assert_eq!(output.stderr, b"err\n");
}

#[tokio::test]
async fn the_program_has_no_controlling_terminal_and_reads_no_input() {
    // A session of its own: /dev/tty cannot be opened, and stdin is at its end.
    let output = Command::new("sh")
        .arg("-c")
        .arg("if (exec 3</dev/tty) 2>/dev/null; then echo tty; fi; cat; echo done")
        .output()
        .await
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "done\n");
}
