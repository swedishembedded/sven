// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one canonical agent
// record on a machine and a server that never disagree, for its clients. If
// your team needs expertise in replicated, append-only agent records then you
// can procure our services by sending an email to info@swedishembedded.com.
//! What a host's journal does so that a server can store it as the
//! conversation's one record: each entry names the answer it belongs to, the
//! server's own facts are appended exactly as the server wrote them (and
//! once), a person's message the server relayed is not recorded a second
//! time, and a journal that diverged from the server's is rebased onto it
//! without losing the host's own entries.

use std::path::Path;
use std::sync::Arc;

use serde_json::json;
use sven_journal::{read, read_raw, Body, Fact, Journal, RawEntry, Role, Writer, WriterKind};
use sven_vocab::SessionEvent;

const CONVERSATION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

fn open(root: &Path) -> Journal {
    Journal::open(root, CONVERSATION, Writer::host("run-1"))
        .unwrap()
        .with_clock(Arc::new(|| 1_766_000_000_000))
}

fn server() -> Writer {
    Writer {
        kind: WriterKind::Server,
        id: "site".into(),
    }
}

/// A fact as a server sends it in `journal_append`.
fn fact(at_ms: u64, body: serde_json::Value) -> Fact {
    Fact {
        thread: "main".into(),
        writer: server(),
        at_ms,
        body,
    }
}

fn answers(root: &Path) -> Vec<(String, Option<String>)> {
    read(root, CONVERSATION)
        .unwrap()
        .into_iter()
        .map(|e| (e.body.kind().to_string(), e.answer_id))
        .collect()
}

#[test]
fn every_entry_names_the_answer_it_belongs_to_through_steering_to_the_turns_end() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.answering(Some("a".into()));
    journal
        .record_event(&SessionEvent::NoteFiled("working".into()))
        .unwrap();
    // A message handed to the running turn: its answer starts where the
    // turn takes it, not where it was handed over.
    journal.steering(Some("b".into()));
    journal
        .record_event(&SessionEvent::NoteFiled("still a".into()))
        .unwrap();
    journal
        .record_event(&SessionEvent::Steered {
            text: "use the lexer".into(),
        })
        .unwrap();
    journal
        .record_event(&SessionEvent::NoteFiled("now b".into()))
        .unwrap();
    journal.record_event(&SessionEvent::TurnComplete).unwrap();
    journal
        .record(Body::message(Role::Host, "between turns"))
        .unwrap();
    journal
        .record_in_answer(
            Body::CommandAccepted {
                request_id: "c".into(),
                command: "message".into(),
                state: None,
                result: None,
            },
            Some("c".into()),
        )
        .unwrap();

    let a = Some("a".to_string());
    let b = Some("b".to_string());
    assert_eq!(
        answers(dir.path()),
        [
            ("message".to_string(), a.clone()),
            ("message".to_string(), a),
            ("message".to_string(), b.clone()),
            ("message".to_string(), b.clone()),
            // The turn's end names the answer that ended.
            ("turn_ended".to_string(), b),
            ("message".to_string(), None),
            ("command_accepted".to_string(), Some("c".into())),
        ]
    );

    // The field is additive: written only when set, and a line of the
    // previous release (no answer) reads as naming none.
    let lines =
        std::fs::read_to_string(dir.path().join(CONVERSATION).join("journal.jsonl")).unwrap();
    let between = lines.lines().nth(5).unwrap();
    assert!(!between.contains("answer_id"), "{between}");
    assert!(lines.lines().next().unwrap().contains(r#""answer_id":"a""#));
}

#[test]
fn a_servers_facts_are_kept_as_written_once_and_what_it_relayed_is_not_recorded_again() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    // A person's message with an attachment (a kind this release does not
    // know) and a decision made in the browser.
    let person = vec![
        fact(
            10,
            json!({"kind":"message","role":"user","content":{"form":"inline","text":"fix it"}}),
        ),
        fact(
            10,
            json!({"kind":"shown_part","role":"user","part":{"type":"file","name":"a.png"}}),
        ),
    ];
    let decision = vec![fact(
        11,
        json!({"kind":"approval_answered","call_id":"call-1","approved":true,"by":"person-1"}),
    )];
    assert_eq!(journal.append_facts(person.clone()).unwrap().len(), 2);
    // Delivered again (a restart before the command was acknowledged):
    // nothing is appended twice.
    assert!(journal.append_facts(person).unwrap().is_empty());
    journal.append_facts(decision).unwrap();

    // The message the server relayed reaches the session as input: the
    // person's words are recorded once, by the server; the next one, which
    // the server did not relay, is the host's to record.
    assert!(journal.person_message_relayed("fix it"));
    assert!(!journal.person_message_relayed("fix it"));
    assert!(journal.decided_elsewhere("call-1"));
    assert!(!journal.decided_elsewhere("call-2"));
    journal
        .record_event(&SessionEvent::UserMessage("typed here".into()))
        .unwrap();

    let raw = read_raw(dir.path(), CONVERSATION).unwrap();
    assert_eq!(raw.len(), 4);
    assert_eq!(raw[1].writer, server());
    assert_eq!(raw[1].at_ms, 10);
    assert_eq!(
        raw[1].body,
        json!({"kind":"shown_part","role":"user","part":{"type":"file","name":"a.png"}}),
        "a kind this release does not know is kept whole, to go back unchanged"
    );
    assert_eq!(raw[3].writer, Writer::host("run-1"));
}

#[test]
fn a_steered_message_the_server_relayed_is_not_recorded_again() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal
        .append_facts(vec![fact(
            10,
            json!({"kind":"message","role":"user","content":{"form":"inline","text":"use the lexer"}}),
        )])
        .unwrap();
    journal
        .record_event(&SessionEvent::Steered {
            text: "use the lexer".into(),
        })
        .unwrap();
    let kinds: Vec<WriterKind> = read(dir.path(), CONVERSATION)
        .unwrap()
        .into_iter()
        .map(|e| e.writer.kind)
        .collect();
    assert_eq!(kinds, [WriterKind::Server]);
}

/// Entries as a server answers them: literal JSON, so the host's reading
/// is held to the server's spelling.
fn served(lines: &[&str]) -> Vec<RawEntry> {
    lines
        .iter()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn the_servers_entries_are_adopted_only_where_its_numbering_continues() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let history = served(&[
        r#"{"conversation":"6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10","thread":"main","seq":1,"writer":{"kind":"server","id":"site-history"},"at_ms":1,"body":{"kind":"message","role":"user","content":{"form":"inline","text":"hi"}}}"#,
        r#"{"conversation":"6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10","thread":"main","seq":2,"writer":{"kind":"server","id":"site-history"},"at_ms":2,"body":{"kind":"shown_part","role":"assistant","part":{"type":"usage"}}}"#,
    ]);
    // Not the next number: refused, and nothing is written.
    assert!(journal.adopt(&history[1..]).is_err());
    assert_eq!(journal.last_seq(), 0);
    journal.adopt(&history).unwrap();
    assert_eq!(journal.last_seq(), 2);
    let next = journal.record(Body::message(Role::User, "next")).unwrap();
    assert_eq!(next.seq, 3, "the host numbers on from the server's head");
    assert_eq!(
        read_raw(dir.path(), CONVERSATION).unwrap()[..2],
        history[..]
    );
}

#[test]
fn a_journal_that_diverged_is_rebased_on_the_servers_and_keeps_its_own_entries_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal.record(Body::message(Role::User, "shared")).unwrap();
    // Recorded while the server numbered the conversation itself.
    journal
        .record(Body::message(Role::Assistant, "only here"))
        .unwrap();
    journal
        .record(Body::message(Role::Assistant, "also stored"))
        .unwrap();
    journal
        .record(Body::DiagnosticFlag {
            flag: sven_journal::DiagnosticKind::Error,
            detail: "about the entry before".into(),
            refs: vec![format!("{CONVERSATION}#2").parse().unwrap()],
        })
        .unwrap();
    // The server holds 1 as the host does, then a fact of its own at 2,
    // and the host's third entry at 3.
    let mut stored = read_raw(dir.path(), CONVERSATION).unwrap()[2].clone();
    stored.seq = 3;
    let server_tail = vec![
        RawEntry {
            seq: 2,
            writer: server(),
            body: json!({"kind":"message","role":"user","content":{"form":"inline","text":"meanwhile"}}),
            ..stored.clone()
        },
        stored,
    ];

    let rebased = journal.rebase(1, &server_tail, None).unwrap();

    let after = read_raw(dir.path(), CONVERSATION).unwrap();
    let texts: Vec<(u64, String)> = after
        .iter()
        .map(|e| {
            let text = e.body["content"]["text"]
                .as_str()
                .or(e.body["detail"].as_str())
                .unwrap()
                .to_string();
            (e.seq, text)
        })
        .collect();
    assert_eq!(
        texts,
        [
            (1, "shared".to_string()),
            (2, "meanwhile".to_string()),
            (3, "also stored".to_string()),
            (4, "only here".to_string()),
            (5, "about the entry before".to_string()),
        ],
        "the server's entries first, the host's own after its head, none twice"
    );
    assert_eq!(
        after[4].body["refs"],
        json!([format!("{CONVERSATION}#4")]),
        "a reference follows the entry it names"
    );
    assert_eq!(rebased.renumbered, [(2, 4), (4, 5)]);
    assert!(
        rebased.kept_aside.exists(),
        "the journal as it was is kept beside it"
    );
    assert_eq!(
        journal.record(Body::message(Role::User, "on")).unwrap().seq,
        6
    );

    // An entry the server will never take is left out, and the rest closes
    // up behind it.
    let head = read_raw(dir.path(), CONVERSATION).unwrap()[..3].to_vec();
    let rebased = journal.rebase(3, &[], Some(4)).unwrap();
    assert_eq!(rebased.dropped, [4]);
    let seqs: Vec<(u64, String)> = read_raw(dir.path(), CONVERSATION)
        .unwrap()
        .iter()
        .map(|e| (e.seq, e.body["kind"].as_str().unwrap().to_string()))
        .collect();
    assert_eq!(
        seqs,
        [
            (1, "message".into()),
            (2, "message".into()),
            (3, "message".into()),
            (4, "diagnostic_flag".into()),
            (5, "message".into()),
        ]
    );
    assert_eq!(read_raw(dir.path(), CONVERSATION).unwrap()[..3], head[..]);
}

/// An entry the server numbered itself, before a host held the conversation.
fn numbered(seq: u64, writer: Writer, role: &str, text: &str) -> RawEntry {
    RawEntry {
        conversation: CONVERSATION.into(),
        thread: "main".into(),
        seq,
        writer,
        at_ms: 5 + seq,
        answer_id: None,
        body: json!({"kind":"message","role":role,"content":{"form":"inline","text":text}}),
    }
}

/// The first message of a conversation is in the server's journal before any
/// host holds the conversation; the host takes that journal over, and then
/// gets the message as input.
#[test]
fn a_message_the_server_recorded_before_the_host_came_is_not_recorded_again() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal
        .adopt(&[numbered(1, server(), "user", "fix it")])
        .unwrap();
    assert!(
        !journal.person_message_relayed("typed here"),
        "another message is the host's to record"
    );
    assert!(journal.person_message_relayed("fix it"));
    assert!(
        !journal.person_message_relayed("fix it"),
        "the same words said again are a message of their own"
    );
}

/// A restart between the server's fact and the input it goes with.
#[test]
fn a_relayed_message_is_still_known_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let body = json!({"kind":"message","role":"user","content":{"form":"inline","text":"fix it"}});
    open(dir.path()).append_facts(vec![fact(10, body)]).unwrap();
    assert!(open(dir.path()).person_message_relayed("fix it"));
}

/// Only the message still waiting for its answer can be the one relayed.
#[test]
fn a_recorded_message_that_was_answered_is_not_taken_for_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    journal
        .adopt(&[
            numbered(1, server(), "user", "again"),
            numbered(2, Writer::host("run-0"), "assistant", "Done."),
        ])
        .unwrap();
    assert!(!journal.person_message_relayed("again"));
}

/// Content longer than an entry holds is kept beside the journal under its
/// digest, and an uploader reads it back by that digest to send it with the
/// entry; a digest that is not one is refused before any file is touched.
#[test]
fn stored_content_is_read_back_by_its_digest() {
    let dir = tempfile::tempdir().unwrap();
    let journal = open(dir.path());
    let long = "x".repeat(sven_journal::INLINE_LIMIT + 1);
    let entry = journal
        .record(Body::Message {
            role: Role::User,
            content: sven_journal::Content::Inline { text: long.clone() },
            reasoning: None,
            attachments: Vec::new(),
            origin: None,
            by: None,
            files: Vec::new(),
            mentions: Vec::new(),
        })
        .unwrap();
    let Body::Message {
        content: sven_journal::Content::Stored { digest, .. },
        ..
    } = entry.body
    else {
        panic!("long content is stored apart: {:?}", entry.body);
    };

    let read = sven_journal::read_payload(dir.path(), CONVERSATION, &digest).unwrap();

    assert_eq!(read.as_deref(), Some(long.as_bytes()));
    assert_eq!(
        sven_journal::read_payload(dir.path(), CONVERSATION, &"0".repeat(64)).unwrap(),
        None
    );
    assert!(sven_journal::read_payload(dir.path(), CONVERSATION, "../journal.jsonl").is_err());
}

/// A reader that shows the words puts back the text of the stored contents
/// it can read; one it cannot read stays stored.
#[test]
fn stored_contents_are_put_back_as_text_where_they_can_be_read() {
    use sven_journal::{Body, Content, Role};
    let mut body = Body::ToolResult {
        call_id: "c1".into(),
        tool: "shell".into(),
        is_error: false,
        output: Content::Stored {
            digest: "a".repeat(64),
            bytes: 5,
        },
        shown: Some(Content::Stored {
            digest: "b".repeat(64),
            bytes: 9,
        }),
        images: Vec::new(),
        artifacts: Vec::new(),
        cut: None,
        file: None,
        failure: None,
        entities: Vec::new(),
    };
    body.inline_stored(|digest, _| digest.starts_with('a').then(|| "hello".to_string()));
    let Body::ToolResult { output, shown, .. } = &body else {
        unreachable!()
    };
    assert_eq!(
        output,
        &Content::Inline {
            text: "hello".into()
        }
    );
    assert!(
        matches!(shown, Some(Content::Stored { .. })),
        "not read: still stored"
    );
    let mut message = Body::message(Role::User, "hi");
    message.inline_stored(|_, _| panic!("nothing stored to read"));
}
