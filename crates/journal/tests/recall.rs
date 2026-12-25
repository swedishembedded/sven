// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that can quote exactly
// what they saw hours ago for its clients. If your team needs expertise in
// exact recall over agent records then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What recall builds on (SL-SPEC-002 CTX-1, CTX-2, CTX-5): a result keeps
//! what its tool said it cut and which file version it read, a compaction is
//! an entry that closes its segment and names what it summarised, entries are
//! found by exact filters, and content that is not there says why.

use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use sven_journal::{
    read, Body, Content, EntryId, Filter, Journal, Kept, Writer, INLINE_LIMIT, MAIN_THREAD,
};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::{
    CompactionStrategyUsed, FileVersion, OutputCut, ReplyFinish, ResultRecord, SampledCall,
    SampledReply, SessionEvent, SubagentUpdate,
};

const CONVERSATION: &str = "c1";

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("run-1"))
        .unwrap()
        .with_clock(Arc::new(|| 5))
}

fn call(id: &str, tool: &str) -> SessionEvent {
    SessionEvent::ReplyFiled(SampledReply {
        text: String::new(),
        reasoning: String::new(),
        calls: vec![SampledCall {
            id: id.into(),
            name: tool.into(),
            arguments: "{}".into(),
        }],
        sampled: None,
        finish: ReplyFinish::Stop,
    })
}

fn finished(id: &str, tool: &str, output: &str, is_error: bool) -> SessionEvent {
    SessionEvent::ToolCallFinished {
        call_id: id.into(),
        tool_name: tool.into(),
        output: output.into(),
        is_error,
        images: Vec::new(),
        artifacts: Vec::new(),
    }
}

fn compacted() -> SessionEvent {
    SessionEvent::ContextCompacted {
        tokens_before: 900,
        tokens_after: 100,
        strategy: CompactionStrategyUsed::Fork,
        turn: 0,
        summary: Some("notes".into()),
    }
}

fn id(seq: u64) -> EntryId {
    EntryId {
        conversation: CONVERSATION.into(),
        seq,
    }
}

#[test]
fn a_result_keeps_what_its_tool_cut_and_the_file_version_it_read() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let record = ResultRecord {
        cut: Some(OutputCut {
            total_bytes: 90_000,
            kept_bytes: 8_000,
            rest: "output buffer b1, gone with the session".into(),
        }),
        file: Some(FileVersion {
            path: "src/lib.rs".into(),
            sha256: "ab".repeat(32),
            bytes: 12,
            modified_ms: Some(7),
        }),
        failure: None,
        entities: Vec::new(),
    };
    journal.record_event(&call("k1", "shell")).unwrap();
    journal
        .record_event(&SessionEvent::ResultShown {
            call_id: "k1".into(),
            is_error: false,
            shown: "short".into(),
            raw: None,
            record: Some(Box::new(record.clone())),
        })
        .unwrap();
    journal
        .record_event(&finished("k1", "shell", "out", false))
        .unwrap();

    let entries = read(dir.path(), CONVERSATION).unwrap();
    let Body::ToolResult { cut, file, .. } = &entries[1].body else {
        panic!("a tool result: {:?}", entries[1].body)
    };
    assert_eq!(cut, &record.cut);
    assert_eq!(file, &record.file);
}

#[test]
fn a_compaction_closes_its_segment_and_names_what_it_summarised_without_deleting_it() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record_event(&call("a", "shell")).unwrap(); // 1
    journal
        .record_event(&finished("a", "shell", "first", true))
        .unwrap(); // 2
    journal.record_event(&compacted()).unwrap(); // 3
    journal.record_event(&call("b", "shell")).unwrap(); // 4
    journal
        .record_event(&finished("b", "shell", "second", false))
        .unwrap(); // 5
    journal.record_event(&compacted()).unwrap(); // 6

    let entries = read(dir.path(), CONVERSATION).unwrap();
    let transition = |seq: usize| match &entries[seq - 1].body {
        Body::ContextTransition { segment, refs, .. } => (*segment, refs.clone()),
        other => panic!("a context transition: {other:?}"),
    };
    // The first opens segment 2 and stands for the first segment's results;
    // the second opens segment 3 and stands for what came after the first.
    assert_eq!(transition(3), (Some(2), vec![id(2)]));
    assert_eq!(transition(6), (Some(3), vec![id(5)]));
    // Nothing is deleted: the first result is still there, as it was.
    let first = journal.get(&id(2)).unwrap().unwrap();
    let Body::ToolResult { output, .. } = first.body else {
        panic!()
    };
    assert_eq!(output, Content::text("first"));
}

#[test]
fn entries_are_selected_by_exact_filters() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record_event(&call("a", "shell")).unwrap(); // 1
    journal
        .record_event(&finished("a", "shell", "boom", true))
        .unwrap(); // 2
    journal.record_event(&call("b", "read_file")).unwrap(); // 3
    journal
        .record_event(&finished("b", "read_file", "text", false))
        .unwrap(); // 4
    journal
        .record_event(&SessionEvent::SubagentStarted {
            call_id: "t".into(),
            handle_id: "x".into(),
            prompt: "look".into(),
            description: String::new(),
            workdir: None,
        })
        .unwrap(); // 5 fork, 6 prompt
    journal
        .record_event(&SessionEvent::SubagentEvent {
            call_id: "t".into(),
            handle_id: "x".into(),
            update: SubagentUpdate::ToolCallFinished {
                id: "c".into(),
                name: "grep".into(),
                output: "found".into(),
                is_error: false,
            },
        })
        .unwrap(); // 7
    let harness = |event| SessionEvent::Harness {
        run_id: "r1".into(),
        event,
    };
    journal
        .record_event(&harness(HarnessEvent::StepStarted {
            step: "build".into(),
            primitive: "agent".into(),
        }))
        .unwrap(); // 8
    journal
        .record_event(&harness(HarnessEvent::StepStarted {
            step: "test".into(),
            primitive: "agent".into(),
        }))
        .unwrap(); // 9

    let entries = read(dir.path(), CONVERSATION).unwrap();
    let seqs = |filter: &Filter| -> Vec<u64> {
        sven_journal::select(&entries, filter)
            .iter()
            .map(|e| e.seq)
            .collect()
    };
    assert_eq!(
        seqs(&Filter {
            errors: true,
            ..Filter::default()
        }),
        [2],
        "every failure since the start"
    );
    assert_eq!(
        seqs(&Filter {
            thread: Some("agent-x".into()),
            kind: Some("tool_result".into()),
            ..Filter::default()
        }),
        [7],
        "the results of a delegated agent's thread"
    );
    assert_eq!(
        seqs(&Filter {
            tool: Some("read_file".into()),
            ..Filter::default()
        }),
        [3, 4]
    );
    assert_eq!(
        seqs(&Filter {
            run: Some("r1".into()),
            step: Some("test".into()),
            ..Filter::default()
        }),
        [9],
        "a step execution by run and step"
    );
    assert_eq!(
        seqs(&Filter {
            thread: Some(MAIN_THREAD.into()),
            after: Some(2),
            kind: Some("tool_call".into()),
            ..Filter::default()
        }),
        [3]
    );
}

#[test]
fn kept_content_says_why_it_is_not_there() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let long = |c: char| c.to_string().repeat(INLINE_LIMIT + 1);
    journal.record_event(&call("a", "shell")).unwrap();
    journal
        .record_event(&finished("a", "shell", &long('r'), false))
        .unwrap();
    journal.record_event(&call("b", "shell")).unwrap();
    journal
        .record_event(&finished("b", "shell", &long('d'), false))
        .unwrap();
    let entries = read(dir.path(), CONVERSATION).unwrap();
    let output = |seq: usize| match &entries[seq - 1].body {
        Body::ToolResult { output, .. } => output.clone(),
        other => panic!("{other:?}"),
    };
    let digest = |content: &Content| match content {
        Content::Stored { digest, .. } => digest.clone(),
        other => panic!("{other:?}"),
    };
    let payloads = dir.path().join(CONVERSATION).join("payloads");
    std::fs::remove_file(payloads.join(digest(&output(2)))).unwrap();
    std::fs::write(payloads.join(digest(&output(4))), "tampered").unwrap();

    let reader = journal.reader();
    assert!(matches!(
        reader.kept(&output(2)).unwrap(),
        Kept::Removed { bytes, .. } if bytes == INLINE_LIMIT as u64 + 1
    ));
    assert!(matches!(
        reader.kept(&output(4)).unwrap(),
        Kept::Damaged { .. }
    ));
    assert_eq!(
        reader.kept(&Content::text("hi")).unwrap(),
        Kept::Text("hi".into())
    );
    assert!(matches!(
        reader
            .kept(&Content::Artifact {
                id: "f1".into(),
                version: Some("2".into())
            })
            .unwrap(),
        Kept::Artifact { .. }
    ));
}

#[test]
fn content_is_found_by_its_digest_or_the_prefix_an_evidence_chunk_is_named_by() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let big = "z".repeat(INLINE_LIMIT + 1);
    journal.record_event(&call("a", "shell")).unwrap(); // 1
    journal
        .record_event(&finished("a", "shell", "small output", false))
        .unwrap(); // 2
    journal.record_event(&call("b", "shell")).unwrap(); // 3
    journal
        .record_event(&finished("b", "shell", &big, false))
        .unwrap(); // 4
    let hex = |text: &str| hex::encode(Sha256::digest(text.as_bytes()));

    let reader = journal.reader();
    let found = reader.find_digest(&hex("small output")[..16]).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, id(2));
    let found = reader.find_digest(&hex(&big)).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].0, id(4));
    assert!(reader.find_digest(&"0".repeat(16)).unwrap().is_empty());
}
