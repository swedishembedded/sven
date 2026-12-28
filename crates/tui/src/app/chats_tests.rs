// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for chats side by side (SL-SPEC-012 ARC-6 to ARC-8, OPEN-7,
//! RST-13): a conversation opened from the library opens in a chat pane of
//! its own beside the other; each pane keeps its own conversation and draft;
//! the pane in focus is the one keys and the input box go to; a
//! conversation a pane shows already is not opened twice; `e` shows the
//! conversation in the pane the person came from; and the window state
//! names each chat pane's conversation.
//!
//! Swedish Embedded AB implements solutions for supervising parallel
//! autonomous agents for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use sven_machines::AgentEvent;
use sven_session_store::SessionId;

use crate::app::App;
use crate::keys::Action;

async fn say(app: &mut App, id: &SessionId, text: &str) {
    app.handle_agent_event(id.clone(), AgentEvent::UserMessage(text.into()))
        .await;
}

/// Two conversations: `alpha`, shown, with a draft, and `beta`, saved.
async fn two() -> (App, SessionId, SessionId) {
    let (mut app, _rx) = App::for_testing();
    let alpha = app.sessions.active_id.clone();
    say(&mut app, &alpha, "the alpha conversation").await;
    app.new_session().await;
    let beta = app.sessions.active_id.clone();
    say(&mut app, &beta, "the beta conversation").await;
    app.switch_session(alpha.clone()).await;
    app.input.buffer = "draft for alpha".into();
    app.input.cursor = app.input.buffer.len();
    (app, alpha, beta)
}

/// ARC-6, OPEN-7: `Enter` in the library opens the conversation in a chat
/// pane beside, with focus; both transcripts show; each pane keeps its own
/// draft; focus decides which conversation the input box writes to.
#[tokio::test]
async fn a_second_conversation_opens_beside_the_first() {
    let (mut app, alpha, beta) = two().await;
    app.open_conversation_beside(beta.clone()).await;
    assert_eq!(app.tab.len(), 2, "a chat pane beside");
    assert_eq!(app.sessions.active_id, beta, "the new pane has focus");
    assert_eq!(app.input.buffer, "", "beta's own draft");
    let screen = app.screen_text(160, 40);
    assert!(screen.contains("the alpha conversation"), "{screen}");
    assert!(screen.contains("the beta conversation"), "{screen}");

    app.input.buffer = "draft for beta".into();
    app.dispatch_action(Action::FocusLastPane).await;
    assert_eq!(app.sessions.active_id, alpha, "focus on alpha's pane");
    assert_eq!(app.input.buffer, "draft for alpha");
    let screen = app.screen_text(160, 40);
    assert!(screen.contains("the beta conversation"), "beta still shows");

    app.open_conversation_beside(beta.clone()).await;
    assert_eq!(app.tab.len(), 2, "not opened twice");
    assert_eq!(app.sessions.active_id, beta);
    assert_eq!(app.input.buffer, "draft for beta", "beta kept its draft");
}

/// OPEN-7: `e` shows the conversation in the chat pane the person came
/// from; the other pane keeps its own.
#[tokio::test]
async fn e_shows_the_conversation_in_the_pane_one_came_from() {
    let (mut app, alpha, beta) = two().await;
    app.new_session().await;
    let gamma = app.sessions.active_id.clone();
    app.switch_session(alpha.clone()).await;
    app.open_conversation_beside(beta.clone()).await;
    app.show_conversation_here(gamma.clone()).await;
    assert_eq!(app.sessions.active_id, gamma);
    assert_eq!(app.tab.len(), 2);
    app.dispatch_action(Action::FocusLastPane).await;
    assert_eq!(app.sessions.active_id, alpha, "the other pane kept alpha");
}

/// RST-13: the window state names the conversation of every chat pane.
#[tokio::test]
async fn the_window_state_names_every_chat_pane_s_conversation() {
    let (mut app, alpha, beta) = two().await;
    app.open_conversation_beside(beta.clone()).await;
    let state = app.window_state();
    let conversations: Vec<Option<String>> = state.tabs[0]
        .panes
        .iter()
        .map(|p| p.conversation.clone())
        .collect();
    assert_eq!(
        conversations,
        [
            Some(alpha.as_str().to_string()),
            Some(beta.as_str().to_string())
        ]
    );
}

/// ARC-8: what is pasted goes to the input box of the chat pane in focus.
#[tokio::test]
async fn a_paste_goes_to_the_chat_pane_in_focus() {
    let (mut app, alpha, beta) = two().await;
    app.open_conversation_beside(beta.clone()).await;
    app.ui.focus = crate::ui::FocusPane::Input;
    app.handle_term_event(crossterm::event::Event::Paste("pasted".into()))
        .await;
    assert_eq!(app.input.buffer, "pasted");
    app.dispatch_action(Action::FocusLastPane).await;
    assert_eq!(app.sessions.active_id, alpha);
    assert_eq!(app.input.buffer, "draft for alpha", "not into alpha");
}

/// RST-13, RST-12: start brings back each chat pane's conversation; one
/// that is gone opens a new conversation, and sven says so.
#[tokio::test]
async fn start_brings_back_every_chat_pane_s_conversation() {
    use crate::app::restore::WindowsStart;
    use crate::app::window_state::WindowStore;
    let (mut app, alpha, beta) = two().await;
    app.open_conversation_beside(beta.clone()).await;
    let mut state = app.window_state();
    app.dispatch_action(Action::FocusLastPane).await;
    app.dispatch_action(Action::OnlyPane).await;
    assert_eq!(app.tab.len(), 1);

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".sven")).unwrap();
    let store = WindowStore::locate(dir.path(), None, None).unwrap();
    let start = |restored| WindowsStart {
        store: store.clone(),
        restored: Ok(Some(restored)),
        layout: None,
        conversation_asked: false,
        missing: 0,
    };
    app.start_windows(start(state.clone())).await;
    assert_eq!(app.tab.len(), 2);
    let screen = app.screen_text(160, 40);
    assert!(screen.contains("the beta conversation"), "{screen}");
    assert_eq!(app.sessions.active_id, beta, "the pane in focus is beta's");

    state.tabs[0].panes[1].conversation = Some("gone-conversation".into());
    app.dispatch_action(Action::OnlyPane).await;
    app.switch_session(alpha).await;
    app.start_windows(start(state)).await;
    assert!(app.ui.toasts.iter().any(|t| t
        .message
        .contains("1 conversation of the last layout is not here any more")));
}

/// RST-10: a conversation the command line asks for takes the chat pane in
/// focus; the conversation that pane held is not put in use.
#[tokio::test]
async fn the_asked_conversation_takes_the_pane_its_state_named_another_for() {
    use crate::app::restore::WindowsStart;
    use crate::app::window_state::WindowStore;
    let (mut app, alpha, beta) = two().await;
    app.open_conversation_beside(beta.clone()).await;
    let state = app.window_state();
    app.dispatch_action(Action::OnlyPane).await;
    app.new_session().await;
    let asked = app.sessions.active_id.clone();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".sven")).unwrap();
    app.start_windows(WindowsStart {
        store: WindowStore::locate(dir.path(), None, None).unwrap(),
        restored: Ok(Some(state)),
        layout: None,
        conversation_asked: true,
        missing: 0,
    })
    .await;
    assert_eq!(
        app.sessions.active_id, asked,
        "the asked conversation is in use"
    );
    assert!(app.chat_has_focus());
    let _ = alpha;
}

/// WIN-6: a split of the chat is a second view of the same conversation,
/// with its own scroll position, as vim shows one buffer in two windows:
/// scrolling one pane leaves the other where it was, and focus back on a
/// pane finds it where it was left.
#[tokio::test]
async fn a_split_chat_keeps_its_own_scroll_position() {
    let (mut app, _rx) = App::for_testing();
    let id = app.sessions.active_id.clone();
    for n in 0..60 {
        say(&mut app, &id, &format!("line number {n:02}")).await;
    }
    app.screen_text(160, 40);
    app.dispatch_action(Action::SplitStacked).await;
    assert_eq!(app.tab.len(), 2, "a second chat pane");
    app.ui.focus = crate::ui::FocusPane::Chat;
    app.dispatch_action(Action::ScrollTop).await;
    let screen = app.screen_text(160, 40);
    assert!(
        screen.contains("line number 00"),
        "the pane in focus is at the top\n{screen}"
    );
    assert!(
        screen.contains("line number 59"),
        "the other pane stays at the end\n{screen}"
    );

    app.dispatch_action(Action::FocusNextPane).await;
    assert!(
        app.chat.auto_scroll,
        "the other pane, now in focus, is where it was: at the end"
    );
    let screen = app.screen_text(160, 40);
    assert!(
        screen.contains("line number 00"),
        "the first pane keeps the top\n{screen}"
    );

    app.dispatch_action(Action::FocusNextPane).await;
    assert_eq!(
        app.chat.scroll_offset, 0,
        "back on the first pane: the top again"
    );
    assert!(!app.chat.auto_scroll);

    // The wheel over the pane not in focus scrolls it alone.
    let other = app
        .tab
        .order()
        .into_iter()
        .find(|p| *p != app.focused_pane())
        .unwrap();
    let rect = app
        .tab
        .arrange(app.ui.tab_area)
        .panes
        .into_iter()
        .find(|(p, _, _)| *p == other)
        .unwrap()
        .1;
    let wheel = |kind| {
        crossterm::event::Event::Mouse(crossterm::event::MouseEvent {
            kind,
            column: rect.x + 2,
            row: rect.y + 3,
            modifiers: crossterm::event::KeyModifiers::NONE,
        })
    };
    for _ in 0..5 {
        app.handle_term_event(wheel(crossterm::event::MouseEventKind::ScrollUp))
            .await;
    }
    assert_eq!(app.chat.scroll_offset, 0, "the pane in focus did not move");
    let left = app.ui.chat_positions[&other];
    assert!(
        !left.auto_scroll && left.scroll_offset > 0,
        "the other pane scrolled up from the end: {left:?}"
    );
}
