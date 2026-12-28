// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for tabs (SL-SPEC-012 W3: WIN-4, WIN-7, WIN-13, TAB-1 to
//! TAB-3, MOU-2): a new tab and a pane moved to one, the tab line under the
//! status line only with two tabs or more, the keys and a click that show a
//! tab, the mark of a hidden tab that waits for the person, and closing a
//! tab's last pane.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::app::App;
use crate::keys::Action;

async fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, mods)))
        .await;
}

/// Presses `C-w` and then `keys`, each a plain character.
async fn window_keys(app: &mut App, keys: &str) {
    key(app, KeyCode::Char('w'), KeyModifiers::CONTROL).await;
    for c in keys.chars() {
        let mods = if c.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::NONE
        };
        key(app, KeyCode::Char(c), mods).await;
    }
}

fn row(screen: &str, index: usize) -> &str {
    screen.lines().nth(index).unwrap_or("")
}

/// TAB-1, WIN-4, TAB-2: with one tab there is no tab line; `C-w t` opens a
/// second tab of a view like the one in focus, and the tab line under the
/// status line names both, the shown one in brackets; `C-w 1` and
/// `C-w g t` show the tabs by number and in turn.
#[tokio::test]
async fn a_second_tab_brings_the_tab_line_and_keys_show_each_tab() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenWork).await;
    let screen = app.screen_text(120, 30);
    assert!(!row(&screen, 1).contains("[1"), "no tab line:\n{screen}");

    window_keys(&mut app, "t").await;
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(
        app.focused_view_name(),
        "work",
        "a view like the one in focus"
    );
    assert_eq!(app.tab.len(), 1, "alone in its tab");
    let screen = app.screen_text(120, 30);
    let line = row(&screen, 1);
    assert!(line.contains("1 ") && line.contains("[2 work]"), "{screen}");

    window_keys(&mut app, "1").await;
    assert_eq!(app.tabs.shown(), 0);
    assert_eq!(app.tab.len(), 2, "the first tab as it was");
    assert!(row(&app.screen_text(120, 30), 1).contains("[1 "));
    window_keys(&mut app, "gt").await;
    assert_eq!(app.tabs.shown(), 1, "C-w g t: the next");
    window_keys(&mut app, "gT").await;
    assert_eq!(app.tabs.shown(), 0, "C-w g T: the previous");

    // `g t` in the chat's transcript, in the vim profile.
    window_keys(&mut app, "p").await;
    assert!(app.chat_has_focus());
    app.ui.focus = crate::ui::FocusPane::Chat;
    key(&mut app, KeyCode::Char('g'), KeyModifiers::NONE).await;
    key(&mut app, KeyCode::Char('t'), KeyModifiers::NONE).await;
    assert_eq!(app.tabs.shown(), 1, "g t in the chat");
}

/// The window command table: `C-w T` moves the pane in focus out of its
/// tree into a new tab of its own.
#[tokio::test]
async fn a_pane_moves_to_a_tab_of_its_own() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenChanges).await;
    assert_eq!(app.tab.len(), 2);
    window_keys(&mut app, "T").await;
    assert_eq!(app.tabs.len(), 2);
    assert_eq!(app.tab.len(), 1);
    assert_eq!(app.focused_view_name(), "changes");
    window_keys(&mut app, "1").await;
    assert_eq!(app.tab.len(), 1, "the pane left the first tab");
    assert_eq!(app.focused_view_name(), "chat");

    // The last pane of a tab cannot move: it is a tab already.
    window_keys(&mut app, "T").await;
    assert_eq!(app.tabs.len(), 2);
}

/// WIN-7: closing the last pane of a tab closes the tab and shows the one
/// shown before it; the last pane of the last tab stays.
#[tokio::test]
async fn closing_a_tab_s_last_pane_closes_the_tab() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenWork).await;
    window_keys(&mut app, "T").await;
    assert_eq!(app.tabs.len(), 2);
    window_keys(&mut app, "c").await;
    assert_eq!(app.tabs.len(), 1, "the tab closed");
    assert_eq!(app.focused_view_name(), "chat");
    let screen = app.screen_text(120, 30);
    assert!(!row(&screen, 1).contains("[1"), "no tab line:\n{screen}");
    window_keys(&mut app, "c").await;
    assert_eq!(app.tab.len(), 1, "the last pane stays");
}

/// TAB-3: a tab that does not show and holds something that waits for the
/// person shows `!` after its name.
#[tokio::test]
async fn a_hidden_tab_that_waits_is_marked() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenAttention).await;
    window_keys(&mut app, "T").await;
    window_keys(&mut app, "1").await;
    let line = row(&app.screen_text(120, 30), 1).to_string();
    assert!(
        line.contains("2 attention") && !line.contains("2 attention!"),
        "{line}"
    );

    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(
        sid,
        sven_machines::AgentEvent::Question {
            id: "q1".into(),
            questions: vec!["Which board?".into()],
            link: None,
        },
    )
    .await;
    app.ui.question_modal = None;
    let line = row(&app.screen_text(120, 30), 1).to_string();
    assert!(line.contains("2 attention!"), "{line}");
}

/// MOU-2: a click on a tab's name shows that tab.
#[tokio::test]
async fn a_click_on_a_tab_s_name_shows_it() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenWork).await;
    window_keys(&mut app, "T").await;
    let screen = app.screen_text(120, 30);
    let column = row(&screen, 1).find("1 ").expect("the first tab's name");
    app.handle_term_event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: u16::try_from(column).unwrap() + 1,
        row: 1,
        modifiers: KeyModifiers::NONE,
    }))
    .await;
    assert_eq!(app.tabs.shown(), 0);
}

/// OPEN-5: with `tui.windows.open: tab` a view opens in a new tab of its
/// own, one screen at a time; its key again closes it and returns to the
/// tab before.
#[tokio::test]
async fn with_the_tab_placement_a_view_opens_in_a_tab_of_its_own() {
    let (mut app, _rx) = App::for_testing();
    app.tui_config.windows.open = sven_frontend::WindowOpen::Tab;
    app.dispatch_action(Action::OpenWork).await;
    assert_eq!(app.tabs.len(), 2);
    assert_eq!((app.tab.len(), app.focused_view_name()), (1, "work"));
    app.dispatch_action(Action::OpenWork).await;
    assert_eq!(app.tabs.len(), 1, "closing the view closes its tab");
    assert_eq!(app.focused_view_name(), "chat");
}
