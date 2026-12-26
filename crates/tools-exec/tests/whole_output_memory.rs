// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the whole output of
// agent commands without holding it in memory, for its clients. If your team
// needs expertise in running commands for LLM agents then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec (SL-SPEC-009 LEN-10): memory does not grow with a command's output.
//! Alone in its process, whose peak it reads.
#![cfg(target_os = "linux")]

use serde_json::json;
use sven_journal::{Body, Content, Journal, Writer};
use sven_tool_api::{Tool, ToolCall};
use sven_tools_exec::ShellTool;
use sven_vocab::SessionEvent;

/// 300 MB where the digest is optimised; without, it takes most of a minute
/// for that, and the bound is as far below 100 MB.
const OUTPUT_MB: u64 = if cfg!(debug_assertions) { 100 } else { 300 };

/// The most that keeping the whole output may add to the call's own peak
/// (its output buffer, whose 16 MiB and line index are there either way):
/// 4 MiB on their way to the disk, the threads and the pieces being copied.
const MOST_MB: u64 = 16;

fn peak_mb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    let kb: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    kb / 1024
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_of_any_length_is_kept_in_bounded_memory() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Journal::open(dir.path(), "c1", Writer::host("h")).unwrap();
    // Without a floor: what is asked here is memory, on whatever disk.
    let run = |outputs| async move {
        let shell = ShellTool::default().with_outputs(outputs);
        let started = std::time::Instant::now();
        let out = shell
            .execute(&ToolCall {
                id: "c".into(),
                name: "shell".into(),
                args: json!({ "shell_command": format!("yes | head -c {OUTPUT_MB}000000") }),
            })
            .await;
        (out, started.elapsed())
    };
    let (_, plain) = run(None).await;
    let before = peak_mb();
    let (out, kept) = run(Some(journal.command_outputs().leaving_free(0))).await;
    let recording = std::time::Instant::now();
    for event in [
        SessionEvent::ResultShown {
            call_id: "c".into(),
            is_error: out.is_error,
            shown: out.content.clone(),
            raw: None,
            record: out.record.clone(),
        },
        SessionEvent::ToolCallFinished {
            call_id: "c".into(),
            tool_name: "shell".into(),
            output: out.content.clone(),
            is_error: out.is_error,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    ] {
        journal.record_event(&event).unwrap();
    }
    let recorded = recording.elapsed();
    let grew = peak_mb() - before;
    println!(
        "{OUTPUT_MB} MB: the peak of {before} MiB grew by {grew} MiB; the call took {kept:?} ({plain:?} without a \
         journal), its entry was on disk {recorded:?} later"
    );
    let body = journal.entries().unwrap().pop().unwrap().body;
    let Body::ToolResult {
        output: Content::Stored { bytes, .. },
        cut: None,
        ..
    } = body
    else {
        panic!("{body:?}");
    };
    assert_eq!(bytes, OUTPUT_MB * 1_000_000);
    assert!(grew <= MOST_MB, "the peak grew by {grew} MiB");
}
