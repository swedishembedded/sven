// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the switch of conversation (SL-SPEC-012 RSP-3, VER-W12,
//! VER-W13): the switch is at once, the chat shows "loading" while a worker
//! reads the store, keys and typed messages are not lost, and only the
//! newest switch's answer is shown. The store is a stand-in that waits for
//! the test to release it; nothing here waits for a time.
//!
//! Swedish Embedded AB implements terminal interfaces that stay responsive
//! while they read large stores, for its clients. If your team needs
//! expertise in responsive terminal user interfaces then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};

use sven_session_store::SessionId;

use crate::agent::AgentRequest;
use crate::app::conversation_load::{ConversationRead, ConversationRequest};
use crate::app::session_manager::SessionEntry;
use crate::app::App;
use crate::chat::segment::ChatSegment;
use crate::keys::Action;

/// A conversation of the store that says `text`.
fn said(text: &str) -> Option<ConversationRead> {
    Some(ConversationRead {
        segments: vec![ChatSegment::Message(sven_model::Message::user(text))],
        call_results: HashMap::new(),
        messages: Vec::new(),
        trajectory: None,
    })
}

/// Registers a saved conversation with a running agent (so the switch
/// spawns none); the receiver is what that agent is sent.
fn saved(app: &mut App, name: &str) -> (SessionId, tokio::sync::mpsc::Receiver<AgentRequest>) {
    let id = SessionId::from_string(name.to_string());
    let (tx, rx) = tokio::sync::mpsc::channel(8);
    let mut entry = SessionEntry::new_blank(name);
    entry.id = id.clone();
    entry.session_path = Some(std::path::PathBuf::from(format!(
        "/nonexistent/{name}.json"
    )));
    entry.agent_tx = Some(tx);
    app.sessions.register(entry);
    (id, rx)
}

/// RSP-1 to RSP-3, VER-W12: with a store that never answers, a switch shows
/// "loading", a typed word is drawn, and a message sent meanwhile is kept
/// and goes to the agent when the conversation arrives.
#[tokio::test]
async fn a_switch_shows_loading_and_keys_work_while_the_store_is_stuck() {
    let (mut app, _rx) = App::for_testing();
    let (release, held) = std_mpsc::channel::<()>();
    let held = Mutex::new(held);
    app.background.reader = Arc::new(move |_request: ConversationRequest| {
        let _ = held.lock().expect("the stand-in's gate").recv();
        said("loaded history")
    });
    let (slow, mut agent_rx) = saved(&mut app, "slow");

    app.switch_session(slow.clone());
    assert_eq!(app.sessions.active_id, slow, "the switch is at once");
    assert!(app.loading_conversation());
    assert!(app.screen_text(80, 24).contains("Loading conversation"));

    app.dispatch_action(Action::FocusInput);
    for c in "steady".chars() {
        app.dispatch_action(Action::InputChar(c));
    }
    assert!(
        app.screen_text(80, 24).contains("steady"),
        "the word is drawn while the store is stuck"
    );
    app.input.buffer.clear();
    app.input.cursor = 0;
    app.enqueue_or_send_text("kept");
    assert_eq!(app.queued_len(), 1, "queued, not sent into a placeholder");
    assert!(agent_rx.try_recv().is_err(), "nothing reached the agent");

    release.send(()).expect("the stand-in waits");
    app.settle_background().await;
    assert!(!app.loading_conversation());
    let screen = app.screen_text(80, 24);
    assert!(screen.contains("loaded history"), "{screen}");
    assert_eq!(app.queued_len(), 0, "the kept message went");
    assert!(agent_rx.try_recv().is_ok(), "to the conversation's agent");
}

/// RSP-3, VER-W13: three switches whose answers come back in the order
/// 3, 1, 2 show the third conversation and never an older one.
#[tokio::test]
async fn the_newest_switch_is_shown_when_answers_come_out_of_order() {
    let (mut app, _rx) = App::for_testing();
    let mut gates = HashMap::new();
    let mut releases = HashMap::new();
    for name in ["a", "b", "c"] {
        let (release, held) = std_mpsc::channel::<()>();
        gates.insert(name.to_string(), held);
        releases.insert(name, release);
    }
    let gates = Mutex::new(gates);
    app.background.reader = Arc::new(move |request: ConversationRequest| {
        let name = request.id.as_str().to_string();
        let gate = gates
            .lock()
            .expect("the gates")
            .remove(&name)
            .expect("one read for each conversation");
        let _ = gate.recv();
        said(&format!("text of {name}"))
    });
    let (a, _a_rx) = saved(&mut app, "a");
    let (b, _b_rx) = saved(&mut app, "b");
    let (c, _c_rx) = saved(&mut app, "c");
    app.switch_session(a);
    app.switch_session(b);
    app.switch_session(c.clone());
    assert_eq!(app.background.outstanding, 3);

    // One answer at a time, taken before the next is released.
    for name in ["c", "a", "b"] {
        releases[name].send(()).expect("the stand-in waits");
        let answer = app
            .background
            .rx
            .as_mut()
            .expect("no event loop took the answers")
            .recv()
            .await
            .expect("the sender lives in the app");
        app.receive_background(answer);
        let screen = app.screen_text(80, 24);
        assert_eq!(app.sessions.active_id, c);
        assert!(screen.contains("text of c"), "after {name}: {screen}");
        assert!(!screen.contains("text of a") && !screen.contains("text of b"));
    }
    assert!(!app.loading_conversation());
}
