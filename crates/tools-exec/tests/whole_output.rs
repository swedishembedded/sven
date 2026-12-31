// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the whole output of
// agent commands without holding it in memory, for its clients. If your team
// needs expertise in running commands for LLM agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec (SL-SPEC-009 LEN-10): every byte a command writes reaches the
//! conversation's journal, however the command ends, and the model is shown
//! exactly what it is shown without one.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use sven_journal::{Body, CommandOutputs, Content, Journal, Writer};
use sven_tool_api::jobs::JobTable;
use sven_tool_api::{Tool, ToolCall, ToolOutput};
use sven_tools_exec::ShellTool;
use sven_vocab::{OutputCut, SessionEvent};

const PATIENCE: Duration = Duration::from_secs(60);
const LONG: &str = "seq 1 30000";

fn long() -> String {
    (1..=30_000).map(|i| format!("{i}\n")).collect()
}

fn open(root: &Path) -> Journal {
    Journal::open(root, "c1", Writer::host("h")).unwrap()
}

fn shell(outputs: Option<CommandOutputs>) -> ShellTool {
    ShellTool {
        buffers_readable: true,
        ..ShellTool::default()
    }
    .with_outputs(outputs)
}

async fn run(shell: &ShellTool, args: Value) -> ToolOutput {
    let call = ToolCall {
        id: "c".into(),
        name: "shell".into(),
        args,
    };
    shell.execute(&call).await
}

/// Records `output` as a session does.
fn record(journal: &Journal, output: &ToolOutput) {
    for event in [
        SessionEvent::ResultShown {
            call_id: "c".into(),
            is_error: output.is_error,
            shown: output.content.clone(),
            raw: None,
            record: output.record.clone(),
        },
        SessionEvent::ToolCallFinished {
            call_id: "c".into(),
            tool_name: "shell".into(),
            output: output.content.clone(),
            is_error: output.is_error,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    ] {
        journal.record_event(&event).unwrap();
    }
}

/// The `n`th output recorded by itself, once it is.
async fn written(journal: &Journal, n: usize) -> Body {
    let deadline = std::time::Instant::now() + PATIENCE;
    while std::time::Instant::now() < deadline {
        let bodies = journal.entries().unwrap().into_iter().map(|e| e.body);
        let mut outputs = bodies.filter(|b| matches!(b, Body::CommandOutput { .. }));
        if let Some(body) = outputs.nth(n) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("nothing was recorded");
}

fn last(journal: &Journal) -> Body {
    journal.entries().unwrap().pop().unwrap().body
}

/// The result with its wall time taken out.
fn without_duration(content: &str) -> String {
    let (before, after) = content.split_once("Duration: ").unwrap();
    let rest = after.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    format!("{before}Duration: {rest}")
}

#[tokio::test]
async fn the_model_is_shown_the_same_and_the_journal_holds_everything() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    for (command, whole) in [
        (LONG.to_string(), long()),
        (format!("{LONG}; exit 3"), long()),
        (
            "seq 1 100".into(),
            (1..=100).map(|i| format!("{i}\n")).collect(),
        ),
    ] {
        let args = json!({ "shell_command": command });
        let plain = run(&shell(None), args.clone()).await;
        let kept = run(&shell(Some(journal.command_outputs())), args).await;
        assert_eq!(
            without_duration(&kept.content),
            without_duration(&plain.content)
        );
        assert_eq!(kept.is_error, plain.is_error);

        record(&journal, &kept);
        let Body::ToolResult {
            output, shown, cut, ..
        } = last(&journal)
        else {
            panic!("a result");
        };
        assert_eq!(journal.content(&output).unwrap(), Some(whole));
        assert_eq!(shown, Some(Content::text(kept.content)));
        assert_eq!(cut, None);
    }
    // A result that left nothing out is the text and its exit line, once.
    let short = run(
        &shell(Some(journal.command_outputs())),
        json!({ "shell_command": "echo a" }),
    )
    .await;
    record(&journal, &short);
    let Body::ToolResult {
        output,
        shown: None,
        cut: None,
        ..
    } = last(&journal)
    else {
        panic!("a result");
    };
    assert_eq!(output, Content::text(short.content));
}

#[tokio::test]
async fn a_command_that_timed_out_keeps_what_it_wrote() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let written = dir.path().join("written");
    let command = format!("{LONG}; touch {}; sleep 300", written.display());
    let tool = shell(Some(journal.command_outputs()));
    let running = tokio::spawn(async move {
        run(
            &tool,
            json!({ "shell_command": command, "timeout_secs": 600 }),
        )
        .await
    });
    while !written.exists() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The limit passes on the test's own clock, once everything is written.
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(601)).await;
    tokio::time::resume();
    let out = running.await.unwrap();
    assert!(
        out.is_error && out.content.contains("timed out"),
        "{}",
        out.content
    );
    record(&journal, &out);
    let Body::ToolResult { output, .. } = last(&journal) else {
        panic!("a result");
    };
    assert_eq!(journal.content(&output).unwrap(), Some(long()));
}

/// The output of a call that never returned (the turn was stopped) and of a
/// background job is recorded by itself, a line it had not ended included.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_command_and_a_background_job_are_recorded_when_they_end() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let seen = dir.path().join("written");
    let command = format!(
        "{LONG}; printf partial; touch {}; sleep 300",
        seen.display()
    );
    let expected = Some(format!("{}partial", long()));

    let tool = shell(Some(journal.command_outputs()));
    let call = tokio::spawn(async move { run(&tool, json!({ "shell_command": command })).await });
    let deadline = std::time::Instant::now() + PATIENCE;
    while !seen.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    call.abort();
    assert!(call.await.is_err());
    let Body::CommandOutput {
        call_id,
        output,
        cut: None,
        ..
    } = written(&journal, 0).await
    else {
        panic!("an output");
    };
    assert_eq!(call_id, "c");
    assert_eq!(journal.content(&output).unwrap(), expected);

    let jobs = Arc::new(JobTable::new());
    let tool = shell(Some(journal.command_outputs())).with_jobs(Arc::clone(&jobs));
    let command = format!("{LONG}; printf partial");
    let out = run(
        &tool,
        json!({ "shell_command": command, "background": true }),
    )
    .await;
    assert!(
        out.record.is_none(),
        "it returns before the output is there"
    );
    record(&journal, &out);
    jobs.wait(1, Some(PATIENCE)).await.unwrap();
    let Body::CommandOutput {
        output, cut: None, ..
    } = written(&journal, 1).await
    else {
        panic!("an output");
    };
    assert_eq!(journal.content(&output).unwrap(), expected);
}

/// The disk rule never touches the command: it runs to its end and its exit
/// code is its own.
#[tokio::test]
async fn a_command_goes_on_when_the_disk_has_no_more_room() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let outputs = journal.command_outputs().leaving_free(u64::MAX);
    let out = run(
        &shell(Some(outputs)),
        json!({ "shell_command": format!("{LONG}; exit 7") }),
    )
    .await;
    assert!(out.content.contains("Exit: 7"), "{}", out.content);
    record(&journal, &out);
    let Body::ToolResult {
        cut:
            Some(OutputCut {
                total_bytes,
                kept_bytes,
                rest,
            }),
        ..
    } = last(&journal)
    else {
        panic!("{:?}", last(&journal));
    };
    assert_eq!(total_bytes, long().len() as u64);
    assert!(kept_bytes < total_bytes);
    assert!(rest.contains("journal.min_free_disk_mb"), "{rest}");
}
