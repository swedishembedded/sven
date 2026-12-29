// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements durable records of agent work that older and
// newer readers can both use, for its clients. If your team needs expertise
// in event-sourced agent records then you can procure our services by sending
// an email to info@swedishembedded.com.
//! What a server records about a conversation (ADR 0014): the fields `by`,
//! `files` and `mentions` of a message, the context use of a turn's end and
//! the kinds `approval_details` and `conversation_moved`. Each is additive:
//! an entry written before reads with none of them, and one written now is
//! spelled as documented.

use serde_json::json;
use sven_journal::{
    Body, ConnectorCall, ContextUse, DataSharing, MoveInitiator, Role, SharingReach,
};

fn read(value: serde_json::Value) -> Body {
    serde_json::from_value(value).expect("an entry body")
}

#[test]
fn a_message_of_before_reads_with_none_of_the_facts_of_a_server() {
    let body = read(json!({
        "kind": "message", "role": "user", "content": {"form": "inline", "text": "hi"}
    }));
    let Body::Message {
        by,
        files,
        mentions,
        ..
    } = body
    else {
        panic!("a message")
    };
    assert_eq!((by, files, mentions), (None, Vec::new(), Vec::new()));
    let ended = read(json!({"kind": "turn_ended"}));
    assert_eq!(
        ended,
        Body::TurnEnded {
            stopped: false,
            partial: None,
            context: None
        }
    );
}

#[test]
fn the_facts_of_a_server_are_spelled_as_documented() {
    let mut message = Body::message(Role::User, "hi");
    if let Body::Message {
        by,
        files,
        mentions,
        ..
    } = &mut message
    {
        *by = Some("person:9f3".into());
        *files = vec!["spec.pdf".into()];
        *mentions = vec!["Calendar".into()];
    }
    assert_eq!(
        serde_json::to_value(&message).unwrap(),
        json!({
            "kind": "message", "role": "user", "content": {"form": "inline", "text": "hi"},
            "by": "person:9f3", "files": ["spec.pdf"], "mentions": ["Calendar"]
        })
    );

    let details = read(json!({
        "kind": "approval_details", "call_id": "c1",
        "connector": {"service": "Tracker", "account": "ana", "tool": "create_issue", "asks": true},
        "data_sharing": {"model": "p/m", "allowed": "once"}
    }));
    assert_eq!(
        details,
        Body::ApprovalDetails {
            call_id: "c1".into(),
            connector: Some(ConnectorCall {
                service: "Tracker".into(),
                account: "ana".into(),
                tool: "create_issue".into(),
                asks: true
            }),
            data_sharing: Some(DataSharing {
                model: "p/m".into(),
                allowed: Some(SharingReach::Once)
            }),
        }
    );

    let ended = Body::TurnEnded {
        stopped: false,
        partial: None,
        context: Some(ContextUse {
            used: 1200,
            window: Some(8000),
        }),
    };
    assert_eq!(
        serde_json::to_value(&ended).unwrap(),
        json!({"kind": "turn_ended", "context": {"used": 1200, "window": 8000}})
    );
}

#[test]
fn a_move_by_a_later_kind_of_asker_reads_as_unknown() {
    let moved = read(json!({
        "kind": "conversation_moved", "to": "Cloud", "initiator": "a later asker"
    }));
    assert_eq!(
        moved,
        Body::ConversationMoved {
            from: None,
            to: "Cloud".into(),
            initiator: MoveInitiator::Unknown,
            goal_cleared: false
        }
    );
    assert_eq!(moved.kind(), "conversation_moved");
}

#[test]
fn the_end_of_a_turn_records_how_full_the_window_was_after_the_last_request() {
    use sven_journal::EventFold;
    use sven_vocab::SessionEvent;

    let usage = |input, output, cache_read, max_tokens| SessionEvent::TokenUsage {
        input,
        output,
        cache_read,
        cache_write: 0,
        cache_read_total: 0,
        cache_write_total: 0,
        max_tokens,
        max_output_tokens: 0,
        cost_usd: None,
        breakdown: None,
    };
    let mut fold = EventFold::default();
    assert!(fold
        .observe(&usage(100, 20, 40, 200_000), "main")
        .is_empty());
    assert!(fold.observe(&usage(0, 10, 0, 0), "main").is_empty());
    let ended = fold.observe(&SessionEvent::TurnComplete, "main");
    assert_eq!(
        ended.into_iter().map(|f| f.body).collect::<Vec<_>>(),
        vec![Body::TurnEnded {
            stopped: false,
            partial: None,
            context: Some(ContextUse {
                used: 170,
                window: Some(200_000)
            })
        }]
    );
}
