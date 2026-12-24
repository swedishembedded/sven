// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Spec (SL-SPEC-002 DIA-1): the journal marks the entries that can show a
//! defect of the system with a `diagnostic_flag` that names them, and leaves
//! the failures that belong to the task unmarked. A tool result whose tool
//! says the failure is not the task's own (a connector that failed), a
//! refused command and a run that failed for a system reason (a publication
//! that was not kept) are flagged; a command that exits non-zero (a compile
//! error) and a refused permission are not.

use std::path::Path;
use std::sync::Arc;

use sven_journal::{Body, DiagnosticKind, Entry, EntryId, Journal, Writer};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::{
    FailureOrigin, ReplyFinish, ResultRecord, SampledCall, SampledReply, SessionEvent,
};

const CONVERSATION: &str = "c1";

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("run-1"))
        .unwrap()
        .with_clock(Arc::new(|| 5))
}

/// A call of `tool` and its failed result, with `origin` when the tool said
/// where the failure came from.
fn failed_call(
    journal: &Journal,
    id: &str,
    tool: &str,
    output: &str,
    origin: Option<FailureOrigin>,
) {
    journal
        .record_event(&SessionEvent::ReplyFiled(SampledReply {
            text: String::new(),
            reasoning: String::new(),
            calls: vec![SampledCall {
                id: id.into(),
                name: tool.into(),
                arguments: "{}".into(),
            }],
            sampled: None,
            finish: ReplyFinish::Stop,
        }))
        .unwrap();
    journal
        .record_event(&SessionEvent::ResultShown {
            call_id: id.into(),
            is_error: true,
            shown: format!("error: {output}"),
            raw: None,
            record: origin.map(|origin| {
                Box::new(ResultRecord {
                    failure: Some(origin),
                    ..ResultRecord::default()
                })
            }),
        })
        .unwrap();
    journal
        .record_event(&SessionEvent::ToolCallFinished {
            call_id: id.into(),
            tool_name: tool.into(),
            output: output.into(),
            is_error: true,
            images: Vec::new(),
            artifacts: Vec::new(),
        })
        .unwrap();
}

fn flags(entries: &[Entry]) -> Vec<(DiagnosticKind, String, Vec<EntryId>)> {
    entries
        .iter()
        .filter_map(|e| match &e.body {
            Body::DiagnosticFlag { flag, detail, refs } => {
                Some((*flag, detail.clone(), refs.clone()))
            }
            _ => None,
        })
        .collect()
}

fn result_id(entries: &[Entry], call: &str) -> EntryId {
    entries
        .iter()
        .find(|e| matches!(&e.body, Body::ToolResult { call_id, .. } if call_id == call))
        .map(Entry::id)
        .expect("the result is journaled")
}

#[test]
fn a_connector_failure_is_flagged_and_names_its_result() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    failed_call(
        &journal,
        "k1",
        "tracker-create_issue",
        "connector tracker: transport closed",
        Some(FailureOrigin::System),
    );

    let entries = journal.entries().unwrap();
    let flags = flags(&entries);
    assert_eq!(flags.len(), 1, "{flags:?}");
    let (kind, detail, refs) = &flags[0];
    assert_eq!(*kind, DiagnosticKind::Error);
    assert!(detail.contains("tracker-create_issue"), "{detail}");
    assert_eq!(refs, &vec![result_id(&entries, "k1")]);
}

#[test]
fn a_compile_error_and_a_refused_permission_belong_to_the_task_and_are_not_flagged() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    failed_call(
        &journal,
        "k1",
        "shell",
        "error[E0308]: mismatched types\nexit code 101",
        None,
    );
    failed_call(
        &journal,
        "k2",
        "write",
        "permission denied: capability WriteFile is not permitted in state \"Planning\"",
        None,
    );
    journal
        .record(Body::ApprovalAnswered {
            call_id: "k3".into(),
            approved: false,
            by: None,
        })
        .unwrap();

    assert!(flags(&journal.entries().unwrap()).is_empty());
}

#[test]
fn a_refused_command_is_flagged() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let refused = journal
        .record(Body::CommandRefused {
            request_id: "r1".into(),
            command: "compact".into(),
            reason: "a turn is running".into(),
            state: None,
        })
        .unwrap();

    let flags = flags(&journal.entries().unwrap());
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert_eq!(flags[0].0, DiagnosticKind::Refused);
    assert_eq!(flags[0].2, vec![refused.id()]);
}

#[test]
fn a_run_that_could_not_publish_is_flagged_and_one_that_failed_its_task_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let failed = |run: &str, code: &str, message: &str| SessionEvent::Harness {
        run_id: run.into(),
        event: HarnessEvent::Failed {
            step: "ship".into(),
            code: code.into(),
            message: message.into(),
            operation: None,
        },
    };
    journal
        .record_event(&failed(
            "r1",
            "publish_failed",
            "task `ship` cannot publish its files: disk full",
        ))
        .unwrap();
    journal
        .record_event(&failed(
            "r2",
            "child_failed",
            "the build step failed its gate",
        ))
        .unwrap();

    let entries = journal.entries().unwrap();
    let flags = flags(&entries);
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert!(flags[0].1.contains("publish_failed"), "{:?}", flags[0]);
    let ended = entries
        .iter()
        .find(|e| matches!(&e.body, Body::RunEnded { run, .. } if run == "r1"))
        .unwrap();
    assert_eq!(flags[0].2, vec![ended.id()]);
}
