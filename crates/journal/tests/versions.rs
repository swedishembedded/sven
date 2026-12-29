// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! ADR 0013: the entries that record versions of a message and withdrawn
//! entries are written as the spec says, read back, skipped by a reader that
//! does not know them, and refused when they name an entry that cannot be
//! named.

use std::path::Path;
use std::sync::Arc;

use sven_journal::{read, Body, EntryId, Journal, Role, VersionCause, Writer};

const CONVERSATION: &str = "0b5f3c2e-1d4a-4e8b-9f10-2a3b4c5d6e7f";

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("host-run-1"))
        .unwrap()
        .with_clock(Arc::new(|| 1_766_000_000_000))
}

fn id(seq: u64) -> EntryId {
    EntryId {
        conversation: CONVERSATION.into(),
        seq,
    }
}

#[test]
fn the_two_kinds_have_the_shapes_the_adr_names() {
    let started = Body::VersionStarted {
        from_entry: id(7),
        cause: VersionCause::Regenerate,
    };
    assert_eq!(
        serde_json::to_value(&started).unwrap(),
        serde_json::json!({
            "kind": "version_started",
            "from_entry": format!("{CONVERSATION}#7"),
            "cause": "regenerate",
        })
    );
    assert_eq!(started.kind(), "version_started");

    let withdrawn = Body::EntriesWithdrawn {
        from_entry: id(7),
        to_entry: id(12),
    };
    let json = serde_json::to_value(&withdrawn).unwrap();
    assert_eq!(json["kind"], "entries_withdrawn");
    assert_eq!(json["to_entry"], format!("{CONVERSATION}#12"));
    assert_eq!(serde_json::from_value::<Body>(json).unwrap(), withdrawn);
    assert_eq!(withdrawn.kind(), "entries_withdrawn");
}

#[test]
fn a_cause_of_a_later_release_reads_as_unknown_and_the_entry_is_kept() {
    let line = serde_json::json!({
        "kind": "version_started",
        "from_entry": format!("{CONVERSATION}#3"),
        "cause": "rewind",
    });
    assert_eq!(
        serde_json::from_value::<Body>(line).unwrap(),
        Body::VersionStarted {
            from_entry: id(3),
            cause: VersionCause::Unknown
        }
    );
}

#[test]
fn versions_are_written_after_what_they_replace_and_read_back_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let asked = journal.record(Body::message(Role::User, "hello")).unwrap();
    journal
        .record(Body::message(Role::Assistant, "hi"))
        .unwrap();
    let started = Body::VersionStarted {
        from_entry: asked.id(),
        cause: VersionCause::Edit,
    };
    journal.record(started.clone()).unwrap();
    journal
        .record(Body::message(Role::User, "hello there"))
        .unwrap();
    let withdrawn = Body::EntriesWithdrawn {
        from_entry: id(3),
        to_entry: id(4),
    };
    journal.record(withdrawn.clone()).unwrap();

    let entries = read(dir.path(), CONVERSATION).unwrap();
    assert_eq!(entries[2].body, started);
    assert_eq!(entries[4].body, withdrawn);
    assert_eq!(entries[2].seq, 3);
}

#[test]
fn an_entry_that_names_what_cannot_be_named_is_refused_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record(Body::message(Role::User, "hello")).unwrap();
    let refused = |body: Body| {
        let e = journal.record(body).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{e}");
    };
    // The entry itself, and one that does not exist yet.
    refused(Body::VersionStarted {
        from_entry: id(2),
        cause: VersionCause::Edit,
    });
    refused(Body::VersionStarted {
        from_entry: id(9),
        cause: VersionCause::Edit,
    });
    // Another conversation's entry.
    refused(Body::VersionStarted {
        from_entry: EntryId {
            conversation: "other".into(),
            seq: 1,
        },
        cause: VersionCause::Retry,
    });
    // A range that runs backwards, and one that reaches ahead.
    refused(Body::EntriesWithdrawn {
        from_entry: id(1),
        to_entry: id(0),
    });
    refused(Body::EntriesWithdrawn {
        from_entry: id(1),
        to_entry: id(5),
    });
    assert_eq!(read(dir.path(), CONVERSATION).unwrap().len(), 1);

    // A range of one entry is a range.
    journal
        .record(Body::EntriesWithdrawn {
            from_entry: id(1),
            to_entry: id(1),
        })
        .unwrap();
}

/// JNL-8: the kinds are read back as written, and a kind after them still
/// reads as unknown, which a reader skips.
#[test]
fn the_kinds_are_read_back_and_a_later_kind_beside_them_is_still_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let conversation_dir = dir.path().join(CONVERSATION);
    std::fs::create_dir_all(&conversation_dir).unwrap();
    let line = |seq: u64, body: &str| {
        format!(
            r#"{{"conversation":"{CONVERSATION}","thread":"main","seq":{seq},"writer":{{"kind":"host","id":"r1"}},"at_ms":5,"body":{body}}}"#
        )
    };
    let lines = [
        line(
            1,
            r#"{"kind":"message","role":"user","content":{"form":"inline","text":"hi"}}"#,
        ),
        line(
            2,
            &format!(
                r#"{{"kind":"version_started","from_entry":"{CONVERSATION}#1","cause":"edit"}}"#
            ),
        ),
    ];
    std::fs::write(
        conversation_dir.join("journal.jsonl"),
        lines.join("\n") + "\n",
    )
    .unwrap();
    let entries = read(dir.path(), CONVERSATION).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[1].body,
        Body::VersionStarted {
            from_entry: id(1),
            cause: VersionCause::Edit
        }
    );
    let raw = serde_json::json!({"kind": "version_started_v2", "from_entry": "x"});
    assert_eq!(serde_json::from_value::<Body>(raw).unwrap(), Body::Unknown);
}

/// The text of each message `shown_entries` shows on `thread`.
fn shown_texts(root: &Path, thread: &str) -> Vec<String> {
    let entries = read(root, CONVERSATION).unwrap();
    sven_journal::shown_entries(&entries, thread)
        .into_iter()
        .filter_map(|e| match &e.body {
            Body::Message {
                content: sven_journal::Content::Inline { text },
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn say(journal: &Journal, role: Role, text: &str) {
    journal.record(Body::message(role, text)).unwrap();
}

fn start(journal: &Journal, from: u64, cause: VersionCause) {
    journal
        .record(Body::VersionStarted {
            from_entry: id(from),
            cause,
        })
        .unwrap();
}

#[test]
fn an_edit_shows_the_new_version_in_place_of_the_replaced_messages() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    say(&journal, Role::User, "one");
    say(&journal, Role::Assistant, "1");
    say(&journal, Role::User, "two");
    say(&journal, Role::Assistant, "2");
    start(&journal, 3, VersionCause::Edit);
    say(&journal, Role::User, "two, edited");
    say(&journal, Role::Assistant, "2b");
    assert_eq!(
        shown_texts(dir.path(), "main"),
        ["one", "1", "two, edited", "2b"]
    );
}

#[test]
fn a_regeneration_and_a_retry_replace_the_answer_and_keep_the_question() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    say(&journal, Role::User, "one");
    say(&journal, Role::Assistant, "first try");
    start(&journal, 2, VersionCause::Regenerate);
    say(&journal, Role::Assistant, "second try");
    start(&journal, 4, VersionCause::Retry);
    say(&journal, Role::Assistant, "third try");
    assert_eq!(shown_texts(dir.path(), "main"), ["one", "third try"]);
}

#[test]
fn withdrawn_entries_are_left_out_and_the_rest_stays() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    say(&journal, Role::User, "one");
    say(&journal, Role::Assistant, "1");
    say(&journal, Role::User, "two");
    say(&journal, Role::Assistant, "2");
    journal
        .record(Body::EntriesWithdrawn {
            from_entry: id(3),
            to_entry: id(4),
        })
        .unwrap();
    say(&journal, Role::User, "three");
    assert_eq!(shown_texts(dir.path(), "main"), ["one", "1", "three"]);
}

#[test]
fn a_branch_keeps_what_its_parent_showed_when_it_was_made() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    say(&journal, Role::User, "one");
    say(&journal, Role::Assistant, "1");
    start(&journal, 2, VersionCause::Regenerate);
    say(&journal, Role::Assistant, "1b");
    let branch = journal.fork(2).unwrap();
    say(&journal, Role::User, "on the branch");
    assert_eq!(
        shown_texts(dir.path(), &branch),
        ["one", "1b", "on the branch"]
    );
}
