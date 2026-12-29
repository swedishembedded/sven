// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements durable records of agent work that older and
// newer readers can both use, for its clients. If your team needs expertise
// in event-sourced agent records then you can procure our services by sending
// an email to info@swedishembedded.com.
//! The journal's entries for a loop in a conversation (SL-SPEC-014 JRN-2,
//! JRN-6, JRN-7): the origin of a loop's prompt, the added fields of an
//! accepted revision, a fill and a verdict. Each is additive: an entry
//! written before reads as it did, and one written now round-trips.

use serde_json::json;
use sven_journal::{select, Body, Content, Entry, Filter, Role, Writer, MAIN_THREAD};
use sven_vocab::loop_plan::{
    ChangedBy, LoopOutline, MessageOrigin, PromptKind, ValueSource, VerdictStatus,
};

fn read(value: serde_json::Value) -> Body {
    serde_json::from_value(value).expect("an entry body")
}

#[test]
fn a_message_written_before_origins_existed_reads_with_none() {
    let body = read(json!({
        "kind": "message", "role": "host", "content": {"form": "inline", "text": "hi"}
    }));
    let Body::Message { origin, role, .. } = body else {
        panic!("a message")
    };
    assert_eq!((origin, role), (None, Role::Host));
}

#[test]
fn a_loop_prompt_is_a_host_message_that_names_run_step_attempt_and_kind() {
    let origin = MessageOrigin::Loop {
        run: "r1".into(),
        step: "refactor".into(),
        item: Some("a.rs".into()),
        attempt: 2,
        turn: 1,
        prompt: PromptKind::Confirm,
    };
    let body = Body::Message {
        role: Role::Host,
        content: Content::text("Is it done?"),
        reasoning: None,
        attachments: Vec::new(),
        origin: Some(origin),
        by: None,
        files: Vec::new(),
        mentions: Vec::new(),
    };
    let wire = serde_json::to_value(&body).unwrap();
    assert_eq!(
        wire["origin"],
        json!({"kind": "loop", "run": "r1", "step": "refactor", "item": "a.rs",
               "attempt": 2, "turn": 1, "prompt": "confirm"})
    );
    assert_eq!(read(wire), body);
}

#[test]
fn an_origin_of_a_later_release_reads_as_unknown_not_as_an_error() {
    let body = read(json!({
        "kind": "message", "role": "host", "content": {"form": "inline", "text": "x"},
        "origin": {"kind": "something-new", "detail": 1}
    }));
    let Body::Message { origin, .. } = body else {
        panic!("a message")
    };
    assert_eq!(origin, Some(MessageOrigin::Unknown));
}

#[test]
fn an_accepted_revision_of_before_reads_and_one_of_now_carries_who_and_what() {
    let old = read(json!({
        "kind": "loop_revision_accepted", "loop_id": "l1", "revision": 1, "digest": "d1"
    }));
    assert!(matches!(
        old,
        Body::LoopRevisionAccepted { by: None, ref operations, outline: None, .. } if operations.is_empty()
    ));

    let now = Body::LoopRevisionAccepted {
        loop_id: "l1".into(),
        revision: 2,
        digest: "d2".into(),
        previous_digest: Some("d1".into()),
        by: Some(ChangedBy::ModelInLoopTurn),
        operations: vec!["add step test".into()],
        bundle: Some(Content::Stored {
            digest: "b".repeat(64),
            bytes: 10,
        }),
        outline: Some(LoopOutline {
            name: "Refactor".into(),
            ..LoopOutline::default()
        }),
        source: Some("each-item".into()),
        source_digest: Some("d0".into()),
    };
    let wire = serde_json::to_value(&now).unwrap();
    assert_eq!(wire["by"], "model_in_loop_turn");
    assert_eq!(wire["source"], "each-item");
    assert_eq!(wire["source_digest"], "d0");
    assert_eq!(read(wire), now);
    assert_eq!(now.payloads(), vec!["b".repeat(64)]);
}

#[test]
fn a_fill_and_a_verdict_record_their_source_and_their_text() {
    let fill = Body::LoopFilled {
        field: "files".into(),
        value: Content::text("[\"a.rs\"]"),
        source: ValueSource::Model,
        found_at: Some("listed src/".into()),
        run: Some("r1".into()),
        step: Some("find".into()),
    };
    assert_eq!(fill.kind(), "loop_filled");
    assert_eq!(read(serde_json::to_value(&fill).unwrap()), fill);

    let verdict = Body::LoopVerdict {
        run: "r1".into(),
        step: "check".into(),
        item: None,
        attempt: 1,
        status: VerdictStatus::Blocked,
        evidence: String::new(),
        obstacle: "src/ is not readable".into(),
        needs: "read access".into(),
    };
    assert_eq!(verdict.kind(), "loop_verdict");
    let wire = serde_json::to_value(&verdict).unwrap();
    assert!(wire.get("evidence").is_none(), "an empty text is left out");
    assert_eq!(read(wire), verdict);
}

#[test]
fn the_session_event_of_a_loop_prompt_is_filed_as_a_host_message_with_its_origin() {
    let origin = MessageOrigin::Loop {
        run: "r1".into(),
        step: "s1".into(),
        item: None,
        attempt: 1,
        turn: 1,
        prompt: PromptKind::Step,
    };
    let notice = sven_vocab::Notice::loop_prompt("Do step one.", origin.clone()).unwrap();
    let mut fold = sven_journal::EventFold::default();
    let filed = fold.observe(&sven_vocab::SessionEvent::Notice(notice), "main");
    let [one] = &filed[..] else {
        panic!("one entry, got {filed:?}")
    };
    assert!(matches!(
        &one.body,
        Body::Message { role: Role::Host, origin: Some(o), .. } if *o == origin
    ));
}

/// What the engine says a run did becomes the entries a pane reads: a `done`
/// verdict, a Blocked step (with its reason, whatever its cause) and a value
/// the model filled.
#[test]
fn the_engine_s_verdicts_blockings_and_fills_are_the_entries_a_pane_reads() {
    use sven_vocab::loop_calls::{AnswerStatus, Verdict};
    use sven_vocab::HarnessEvent;
    let mut fold = sven_journal::EventFold::default();
    let mut file = |event: HarnessEvent| {
        fold.observe(
            &sven_vocab::SessionEvent::Harness {
                run_id: "r1".into(),
                event,
            },
            "main",
        )
        .into_iter()
        .map(|f| f.body)
        .collect::<Vec<_>>()
    };
    let done = file(HarnessEvent::Verdict {
        step: "refactor".into(),
        item: Some("a.rs".into()),
        attempt: 2,
        form: "call".into(),
        verdict: Verdict {
            status: AnswerStatus::Done,
            evidence: "uses the new logger".into(),
            obstacle: String::new(),
            needs: Vec::new(),
        },
    });
    assert!(matches!(
        &done[..],
        [Body::LoopVerdict { status: VerdictStatus::Done, attempt: 2, item: Some(i), evidence, .. }]
            if i == "a.rs" && evidence == "uses the new logger"
    ));
    let blocked = file(HarnessEvent::Blocked {
        step: "test".into(),
        task: Some("test".into()),
        item: None,
        attempt: 1,
        reason: "the check failed after 2 repairs".into(),
        evidence: "1 test failed".into(),
        needs: Vec::new(),
    });
    assert!(matches!(
        &blocked[..],
        [Body::LoopVerdict { status: VerdictStatus::Blocked, obstacle, evidence, .. }]
            if obstacle == "the check failed after 2 repairs" && evidence == "1 test failed"
    ));
    let filled = file(HarnessEvent::Filled {
        name: "files".into(),
        source: ValueSource::Model,
        found_at: Some("grep".into()),
        step: "list".into(),
        preview: "[\"a.rs\"]".into(),
    });
    assert!(matches!(
        &filled[..],
        [Body::LoopFilled { field, source: ValueSource::Model, found_at: Some(at), .. }]
            if field == "files" && at == "grep"
    ));
}

/// A loop's verdicts, fills and the thread a step opened are found by the run
/// and step they name, as the other entries of a step are.
#[test]
fn a_verdict_a_fill_and_a_step_thread_are_selected_by_their_run_and_step() {
    let entry = |seq, body| Entry {
        conversation: "c1".into(),
        thread: MAIN_THREAD.into(),
        seq,
        writer: Writer::host("h1"),
        at_ms: seq,
        answer_id: None,
        body,
    };
    let entries = [
        entry(
            1,
            Body::LoopVerdict {
                run: "r1".into(),
                step: "check".into(),
                item: None,
                attempt: 1,
                status: VerdictStatus::Done,
                evidence: "passed".into(),
                obstacle: String::new(),
                needs: String::new(),
            },
        ),
        entry(
            2,
            Body::LoopFilled {
                field: "files".into(),
                value: Content::text("[]"),
                source: ValueSource::Model,
                found_at: None,
                run: Some("r1".into()),
                step: Some("check".into()),
            },
        ),
        entry(
            3,
            Body::LoopFilled {
                field: "files".into(),
                value: Content::text("[]"),
                source: ValueSource::Person,
                found_at: None,
                run: None,
                step: None,
            },
        ),
        entry(
            4,
            Body::ThreadOpened {
                thread: "step-r1-check".into(),
                parent: MAIN_THREAD.into(),
                what: sven_journal::ThreadWhat::Step,
                opened_by: "check".into(),
                run: Some("r1".into()),
                step: Some("check".into()),
                item: None,
                attempt: Some(1),
                call: None,
            },
        ),
    ];
    let found = select(
        &entries,
        &Filter {
            run: Some("r1".into()),
            step: Some("check".into()),
            ..Filter::default()
        },
    );
    assert_eq!(
        found.iter().map(|e| e.seq).collect::<Vec<_>>(),
        [1, 2, 4],
        "an input filled before a run names neither"
    );
}
