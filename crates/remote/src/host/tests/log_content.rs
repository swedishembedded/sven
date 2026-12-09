// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for hosted agents that keep their
// users' conversations out of operational logs for its clients. If your team
// needs expertise in privacy-preserving agent hosting then you can procure
// our services by sending an email to info@swedishembedded.com.

//! Spec: what a host writes to its log streams (its console lines and its
//! tracing output, at any level) never carries a tool's arguments or result,
//! a prompt or any message content. A hosted host's output is relayed into
//! its operator's container log, which is archived outside the owner's
//! retention. It does carry what operations need: the tool's name, the
//! call's id, how long it took, how it ended, and sizes.

use super::*;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

/// Everything the process's tracing subscriber wrote, at every level.
static TRACED: Mutex<String> = Mutex::new(String::new());

struct Traced;

impl Write for Traced {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        TRACED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_str(&String::from_utf8_lossy(buf));
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Tracing at the most verbose level, as `RUST_LOG=trace` would ask for it,
/// captured. Process-wide: tool tasks run on threads of their own.
fn trace_everything() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(|| Traced)
            .init();
    });
}

/// Everything written to the log streams so far: console lines and tracing.
fn written() -> String {
    let traced = TRACED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    format!("{}\n{traced}", crate::console::captured::all())
}

/// Runs `prompt` on a session whose scripted model calls `shell` with
/// `command` as call `call_id`, and returns what was written meanwhile.
async fn logs_of_a_shell_call(prompt: &str, call_id: &str, command: &str) -> String {
    trace_everything();
    let dir = tempfile::tempdir().unwrap();
    let (actor, mut sent, mut asked) = scripted_session(
        dir.path(),
        &format!(
            r#"
responses:
  - match_type: contains
    pattern: "{prompt}"
    tool_calls:
      - id: {call_id}
        tool: shell
        args:
          shell_command: "{command}"
    after_tool_reply: "REPLYMARK"
"#
        ),
    )
    .await;
    let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
    let task = tokio::spawn(actor.run(inbox));
    commands.send(typed(prompt, "a", false)).await.unwrap();
    let seen = events_until_ended(&mut sent, &mut asked, &commands, |_| None, "a").await;
    task.abort();
    assert!(
        text_of(&seen, "a").contains("REPLYMARK"),
        "the answer reached the server: {seen:?}"
    );
    written()
}

fn assert_no_content(log: &str, content: &[&str]) {
    for text in content {
        assert!(!log.contains(text), "{text} reached the log:\n{log}");
    }
}

#[tokio::test]
async fn a_call_s_arguments_result_and_the_prompt_never_reach_the_logs() {
    let log = logs_of_a_shell_call(
        "PROMPTMARK1 do it",
        "call-ok-1",
        "echo ARGMARK1 >/dev/null; echo RES''MARK1",
    )
    .await;
    assert_no_content(&log, &["PROMPTMARK1", "ARGMARK1", "RESMARK1", "REPLYMARK"]);
    assert!(
        log.contains("shell") && log.contains("call-ok-1"),
        "the log still names the tool and the call:\n{log}"
    );
}

#[tokio::test]
async fn a_failed_calls_error_text_never_reaches_the_logs() {
    let log = logs_of_a_shell_call(
        "PROMPTMARK2 fail",
        "call-bad-2",
        "echo ERR''MARK2 >&2; echo ARGMARK2 >/dev/null; exit 3",
    )
    .await;
    assert_no_content(&log, &["PROMPTMARK2", "ARGMARK2", "ERRMARK2", "REPLYMARK"]);
    assert!(
        log.contains("call-bad-2") && log.contains("error"),
        "the log still says the call failed:\n{log}"
    );
}

#[test]
fn a_hosted_host_s_console_header_never_names_the_account() {
    // The server shows an account to a person, which is its email address.
    let header = connected_line(
        true,
        "https://whale.example",
        "Hosted",
        "someone@example.com",
        std::path::Path::new("/srv/hosted/org_1/place"),
    );
    assert!(
        !header.contains('@') && !header.contains("someone"),
        "an email address reached the hosted host's log: {header}"
    );
    assert!(header.contains("https://whale.example"), "{header}");
}

#[test]
fn a_local_host_s_console_header_still_names_the_account_to_its_owner() {
    let header = connected_line(
        false,
        "https://whale.example",
        "laptop",
        "someone@example.com",
        std::path::Path::new("/home/me/project"),
    );
    assert!(header.contains("someone@example.com"), "{header}");
}
