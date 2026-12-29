// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The rules of what an ACP client is told of a running host.

use super::*;

fn input(session: Uuid, text: &str, answer: &str) -> Observed {
    Observed::Command(ControlCommand::SendInput {
        invoke: None,
        session_id: session,
        text: text.into(),
        answer_id: Some(answer.into()),
        attachments: Vec::new(),
        steer: false,
        ask_every_tool: false,
        author: None,
        ocr_model: None,
        mentioned_connectors: Vec::new(),
        traceparent: None,
        tracestate: None,
    })
}

fn event(session: Uuid, event: SessionEvent, answer: &str) -> Observed {
    Observed::Event(ControlEvent::Session {
        session_id: session,
        event,
        answer_id: Some(answer.into()),
        part: None,
        offset: None,
    })
}

fn user_messages(out: &[Out]) -> Vec<String> {
    out.iter()
        .filter_map(|o| match o {
            Out::UserMessage { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_turn_started_in_the_web_shows_the_persons_message_and_the_answer() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    let out = watch.observe(input(s, "from the phone", "a1"));
    assert_eq!(user_messages(&out), ["from the phone"]);
    let out = watch.observe(event(s, SessionEvent::TextDelta("hi".into()), "a1"));
    assert!(matches!(&out[..], [Out::Event { answer: Some(a), .. }] if a == "a1"));
}

#[test]
fn this_clients_own_message_is_not_echoed_whenever_its_input_arrives() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);

    // The host takes the input before the post has answered: held, then
    // dropped as ours.
    watch.posting(s);
    assert!(watch.observe(input(s, "mine", "a1")).is_empty());
    assert!(user_messages(&watch.posted(s, Some("a1"))).is_empty());

    // The post answers first; the input comes after and is known as ours.
    watch.posting(s);
    assert!(watch.posted(s, Some("a2")).is_empty());
    assert!(user_messages(&watch.observe(input(s, "mine again", "a2"))).is_empty());
}

#[test]
fn identical_messages_from_two_places_are_told_apart_by_their_answer() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    watch.posting(s);
    // Someone in the web sends the same words while this client posts.
    assert!(watch.observe(input(s, "same", "web")).is_empty());
    let released = watch.posted(s, Some("mine"));
    assert_eq!(user_messages(&released), ["same"]);
}

#[test]
fn a_failed_post_releases_everything_it_held() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    watch.posting(s);
    assert!(watch.observe(input(s, "web", "w1")).is_empty());
    assert_eq!(user_messages(&watch.posted(s, None)), ["web"]);
}

#[test]
fn a_turns_end_is_remembered_for_a_prompt_that_asks_late() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    watch.observe(event(s, SessionEvent::TurnComplete, "a1"));
    watch.observe(event(
        s,
        SessionEvent::Aborted {
            partial_text: String::new(),
        },
        "a2",
    ));
    assert_eq!(watch.ending("a1"), Some(Ending::Complete));
    assert_eq!(watch.ending("a2"), Some(Ending::Cancelled));
    assert_eq!(watch.ending("a3"), None);
}

#[test]
fn a_session_from_elsewhere_is_announced_once_and_not_reported_in_detail() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    let first = watch.observe(Observed::Command(ControlCommand::NewSession {
        id: s,
        working_dir: None,
        history: Vec::new(),
        replace_history: false,
        reply_language: None,
    }));
    assert!(matches!(&first[..], [Out::SessionsChanged]));
    assert!(watch.observe(input(s, "x", "a1")).is_empty());
    assert!(watch
        .observe(event(s, SessionEvent::TextDelta("y".into()), "a1"))
        .is_empty());
    // Its end is still remembered: the client may open it and ask.
    watch.observe(event(s, SessionEvent::TurnComplete, "a1"));
    assert_eq!(watch.ending("a1"), Some(Ending::Complete));
}

#[test]
fn a_waiting_call_is_asked_and_withdrawn_once_decided_anywhere() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    let asked = watch.observe(Observed::Event(ControlEvent::ToolNeedsApproval {
        session_id: s,
        call_id: "c1".into(),
        tool_name: "shell".into(),
        args: serde_json::json!({"command": "ls"}),
        answer_id: Some("a1".into()),
        run: None,
    }));
    assert!(matches!(&asked[..], [Out::Ask { call_id, .. }] if call_id == "c1"));
    // Decided in the web: the server relays it to the host.
    let decided = watch.observe(Observed::Command(ControlCommand::ApproveTool {
        session_id: s,
        call_id: "c1".into(),
    }));
    assert!(matches!(&decided[..], [Out::Decided { call_id, .. }] if call_id == "c1"));
    // Decided again (the relay of this client's own decision): no news.
    assert!(watch
        .observe(Observed::Command(ControlCommand::DenyTool {
            session_id: s,
            call_id: "c1".into(),
            reason: None,
        }))
        .is_empty());
}

/// Spec (IM-10): a turn another surface started is a running turn of an open
/// conversation, until its end; a steer is not a turn of its own.
#[test]
fn a_turn_started_elsewhere_runs_until_it_ends() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    assert!(!watch.turn_runs(s));
    watch.observe(input(s, "from the phone", "a1"));
    assert!(watch.turn_runs(s));
    watch.observe(event(s, SessionEvent::TurnComplete, "a1"));
    assert!(!watch.turn_runs(s));
}

#[test]
fn a_turn_in_a_conversation_the_client_did_not_open_is_not_tracked() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.observe(input(s, "elsewhere", "a1"));
    assert!(!watch.turn_runs(s));
}

#[test]
fn a_late_event_of_an_ended_turn_does_not_make_it_run_again() {
    let mut watch = Watch::default();
    let s = Uuid::new_v4();
    watch.open(s);
    watch.observe(event(s, SessionEvent::TurnComplete, "a1"));
    watch.observe(event(s, SessionEvent::TextDelta("late".into()), "a1"));
    assert!(!watch.turn_runs(s));
}
