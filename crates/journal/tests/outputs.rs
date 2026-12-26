// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that keep the
// whole output of every command without filling memory or disk, for its
// clients. If your team needs expertise in durable capture of long-running
// programs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The whole output of a command (SL-SPEC-009 LEN-10): kept whatever its
//! length while the disk has room, counted to its end when it has not, and
//! nothing left behind.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sven_journal::{
    read, Body, CommandOutputs, Content, Journal, JournalReader, Kept, OutputWriter, Writer,
};
use sven_vocab::{OutputCut, ResultRecord, SessionEvent};

const CONVERSATION: &str = "c1";
const RETURNED: &str = "head\n[... lines omitted ...]\ntail\n\nExit: 0";
const PATIENCE: Duration = Duration::from_secs(60);

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("h")).unwrap()
}

fn spools(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root.join(CONVERSATION).join("spool"))
        .map(|dir| dir.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

fn payloads(root: &Path) -> usize {
    std::fs::read_dir(root.join(CONVERSATION).join("payloads")).map_or(0, Iterator::count)
}

fn write(writer: &OutputWriter, text: &[u8]) {
    for piece in text.chunks(10_000) {
        writer.write(piece.to_vec(), ());
    }
}

/// The result of call `c`, as the kernel tells it.
fn result(writer: OutputWriter, is_error: bool) -> [SessionEvent; 2] {
    let mut record = ResultRecord {
        cut: Some(OutputCut {
            total_bytes: 1,
            kept_bytes: RETURNED.len() as u64,
            rest: "the session's buffer".into(),
        }),
        ..ResultRecord::default()
    };
    writer.finish().attach(&mut record);
    let shown = if is_error {
        format!("error: {RETURNED}")
    } else {
        RETURNED.into()
    };
    [
        SessionEvent::ResultShown {
            call_id: "c".into(),
            is_error,
            shown,
            raw: None,
            record: Some(Box::new(record)),
        },
        SessionEvent::ToolCallFinished {
            call_id: "c".into(),
            tool_name: "shell".into(),
            output: RETURNED.into(),
            is_error,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    ]
}

fn recorded(journal: &Journal, outputs: &CommandOutputs, text: &[u8]) -> Body {
    let writer = outputs.open("c", "shell").unwrap();
    write(&writer, text);
    for event in result(writer, false) {
        journal.record_event(&event).unwrap();
    }
    journal.entries().unwrap().pop().unwrap().body
}

/// The lines of an output longer than an entry holds.
fn long() -> String {
    (0..40_000).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn a_result_holds_the_whole_output_and_what_the_model_was_shown() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    for (text, stored) in [(long(), true), ("line\n".repeat(200), false)] {
        let body = recorded(&journal, &journal.command_outputs(), text.as_bytes());
        let Body::ToolResult {
            output, shown, cut, ..
        } = body
        else {
            panic!("{body:?}");
        };
        assert_eq!(matches!(output, Content::Stored { .. }), stored);
        assert_eq!(journal.content(&output).unwrap(), Some(text));
        assert_eq!(shown, Some(Content::text(RETURNED)));
        assert_eq!(cut, None, "the record lacks nothing");
    }
    assert_eq!(spools(dir.path()), Vec::<PathBuf>::new());
}

#[test]
fn a_failed_result_is_shown_as_the_model_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let writer = journal.command_outputs().open("c", "shell").unwrap();
    write(&writer, long().as_bytes());
    for event in result(writer, true) {
        journal.record_event(&event).unwrap();
    }
    let body = journal.entries().unwrap().pop().unwrap().body;
    let Body::ToolResult { shown, output, .. } = body else {
        panic!("{body:?}");
    };
    assert_eq!(shown, Some(Content::text(format!("error: {RETURNED}"))));
    assert_eq!(journal.content(&output).unwrap(), Some(long()));
}

/// Bytes that are not text are kept as every view shows them, wherever the
/// pieces they came in were cut.
#[test]
fn bytes_that_are_not_text_are_kept_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let mut bytes = "höst \u{1f342}\n".repeat(5_000).into_bytes();
    bytes.extend([b'a', 0xff, 0xe2, 0x82, b'\n', 0xf0, 0x9f]);
    let writer = journal.command_outputs().open("c", "shell").unwrap();
    for piece in bytes.chunks(7) {
        writer.write(piece.to_vec(), ());
    }
    for event in result(writer, false) {
        journal.record_event(&event).unwrap();
    }
    let body = journal.entries().unwrap().pop().unwrap().body;
    let Body::ToolResult { output, .. } = body else {
        panic!("{body:?}");
    };
    assert_eq!(
        journal.content(&output).unwrap(),
        Some(String::from_utf8_lossy(&bytes).into_owned())
    );
}

/// The disk fills while a command writes without an end: what was kept stays,
/// the command is counted to its end, the entry says so and the person is
/// told once.
#[test]
fn an_endless_output_ends_at_the_room_that_stays_free() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let told = Arc::new(Mutex::new(Vec::new()));
    let free = Arc::new(AtomicU64::new(200 << 20));
    let outputs = {
        let (told, root, free) = (
            Arc::clone(&told),
            dir.path().to_path_buf(),
            Arc::clone(&free),
        );
        journal
            .command_outputs()
            .leaving_free(100 << 20)
            .telling(move |text| told.lock().unwrap().push(text))
            // A disk that holds nothing but the spool.
            .measuring(move |_| {
                let used: u64 = spools(&root)
                    .iter()
                    .filter_map(|p| p.metadata().ok())
                    .map(|m| m.len())
                    .sum();
                Ok(free.load(Ordering::SeqCst) - 10 * used)
            })
    };
    // Ten times what it writes is used, so the floor is 10 MiB away.
    let piece = vec![b'y'; 1 << 20];
    let writer = outputs.open("c", "shell").unwrap();
    for _ in 0..40 {
        writer.write(piece.clone(), ());
    }
    for event in result(writer, false) {
        journal.record_event(&event).unwrap();
    }
    let body = journal.entries().unwrap().pop().unwrap().body;
    let Body::ToolResult {
        output,
        cut: Some(cut),
        ..
    } = body
    else {
        panic!("{body:?}");
    };
    assert_eq!(cut.total_bytes, 40 << 20, "counted to its end");
    assert!(
        cut.kept_bytes >= 10 << 20 && cut.kept_bytes <= 20 << 20,
        "past the floor by less than one measurement: {}",
        cut.kept_bytes
    );
    let Content::Stored { bytes, .. } = output else {
        panic!("{output:?}");
    };
    assert_eq!(bytes, cut.kept_bytes);
    assert!(cut.rest.contains("less than 100 MiB free"), "{}", cut.rest);

    // No room at all: the start of it still fits in the entry.
    free.store(0, Ordering::SeqCst);
    let Body::ToolResult { output, cut, .. } = recorded(
        &journal,
        &outputs.clone().leaving_free(u64::MAX),
        long().as_bytes(),
    ) else {
        panic!();
    };
    let Content::Inline { text } = &output else {
        panic!("{output:?}");
    };
    assert!(!text.is_empty() && long().starts_with(text.as_str()));
    let cut = cut.unwrap();
    assert_eq!(cut.kept_bytes, text.len() as u64);
    assert_eq!(cut.total_bytes, long().len() as u64);

    let told = told.lock().unwrap();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("journal.min_free_disk_mb"), "{}", told[0]);
}

/// A background command, or one that was cut off, has no result that holds
/// its output: it is an entry of its own, of the thread and the answer the
/// command started in, also when its session has let the journal go.
#[test]
fn an_output_without_a_result_is_an_entry_of_its_own() {
    let dir = tempfile::tempdir().unwrap();
    for text in [long(), "short\n".into()] {
        let journal = open(dir.path());
        journal.answering(Some("a1".into()));
        let writer = journal.command_outputs().open("job", "shell").unwrap();
        journal.answering(None);
        write(&writer, text.as_bytes());
        drop(journal);
        drop(writer);
        // Opening waits for the last output of the conversation.
        let journal = open(dir.path());
        let entry = journal.entries().unwrap().pop().unwrap();
        assert_eq!(entry.answer_id.as_deref(), Some("a1"));
        let Body::CommandOutput {
            call_id,
            tool,
            output,
            cut: None,
        } = &entry.body
        else {
            panic!("{entry:?}");
        };
        assert_eq!((call_id.as_str(), tool.as_str()), ("job", "shell"));
        assert_eq!(journal.content(output).unwrap(), Some(text));
        assert_eq!(
            entry.body.payloads().len(),
            usize::from(matches!(output, Content::Stored { .. })),
            "a host sends it as every content"
        );
    }
}

#[test]
fn a_command_that_wrote_nothing_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    drop(journal.command_outputs().open("job", "shell").unwrap());
    assert_eq!(read(dir.path(), CONVERSATION).unwrap(), []);
    let outputs = journal.command_outputs();
    drop(journal);
    assert!(
        outputs.open("c", "shell").is_none(),
        "the journal is closed"
    );
}

/// A result nobody records (its session ended first) keeps no file.
#[test]
fn an_output_that_is_not_recorded_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let writer = journal.command_outputs().open("c", "shell").unwrap();
    write(&writer, long().as_bytes());
    let events = result(writer, false);
    drop(events);
    let deadline = std::time::Instant::now() + PATIENCE;
    while !spools(dir.path()).is_empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(spools(dir.path()), Vec::<PathBuf>::new());
    assert_eq!(payloads(dir.path()), 0);
}

/// What a killed process left goes when a journal is opened; what is being
/// written stays.
#[test]
fn the_spool_of_a_killed_process_is_removed_and_a_running_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let writer = journal.command_outputs().open("c", "shell").unwrap();
    write(&writer, long().as_bytes());
    while spools(dir.path()).is_empty() {
        std::thread::sleep(Duration::from_millis(5));
    }
    let running = spools(dir.path());
    let stale = dir.path().join(CONVERSATION).join("spool/1-1-1");
    let other = dir.path().join("c2/spool/1-1-1");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    for left in [&stale, &other] {
        std::fs::write(left, "left").unwrap();
    }
    // Another conversation of the same root, through another path of it so
    // that this process looks at the root again.
    let root = dir.path().join("c2/..");
    drop(Journal::open(&root, "c3", Writer::host("h")).unwrap());
    let deadline = std::time::Instant::now() + PATIENCE;
    while (stale.exists() || other.exists()) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!stale.exists() && !other.exists());
    assert_eq!(spools(dir.path()), running);

    for event in result(writer, false) {
        journal.record_event(&event).unwrap();
    }
    let body = journal.entries().unwrap().pop().unwrap().body;
    let Body::ToolResult { output, .. } = body else {
        panic!("{body:?}");
    };
    let kept = JournalReader::new(dir.path(), CONVERSATION)
        .kept(&output)
        .unwrap();
    assert_eq!(kept, Kept::Text(long()));
}
