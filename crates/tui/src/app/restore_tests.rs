// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for what start restores (SL-SPEC-012 section 13.3, VER-W10):
//! the windows come back as they were left, the order of RST-9, the chat
//! pane of a conversation the command line asks for, the notices, and that
//! restore sends nothing to the agent and writes no named layout.
//!
//! Swedish Embedded AB implements terminal interfaces that come back as the
//! person left them, for its clients. If your team needs expertise in
//! extensible terminal user interfaces then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::Path;

use crate::app::restore::WindowsStart;
use crate::app::window_state::{WindowState, WindowStore};
use crate::app::App;
use crate::keys::Action;

/// A store in a project made in `dir`.
fn store(dir: &Path) -> WindowStore {
    std::fs::create_dir_all(dir.join(".sven")).unwrap();
    WindowStore::locate(dir, None, None).expect("a project store")
}

fn start(
    store: WindowStore,
    restored: Result<Option<WindowState>, String>,
    layout: Option<&str>,
) -> WindowsStart {
    WindowsStart {
        store,
        restored,
        layout: layout.map(str::to_string),
        conversation_asked: false,
        missing: 0,
    }
}

fn names(app: &App) -> Vec<String> {
    app.tab
        .order()
        .into_iter()
        .filter_map(|id| app.tab.pane(id).map(|p| p.view.name().to_string()))
        .collect()
}

fn toasted(app: &App, words: &str) -> bool {
    app.ui.toasts.iter().any(|t| t.message.contains(words))
}

/// VER-W10, RST-1: windows left with two tabs, a pin and a pane in focus
/// come back the same, and restore sends nothing to the agent (RST-14).
#[tokio::test]
async fn the_windows_come_back_as_they_were_left() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, _rx) = App::for_testing();
    app.apply_layout("review").await;
    let changes = app.tab.find("changes").unwrap();
    app.tab.set_focus(changes);
    app.dispatch_action(Action::PinPane).await;
    app.dispatch_action(Action::NewTab).await;
    app.dispatch_action(Action::GoToTab(1)).await;
    let left = app.window_state();
    let store = store(dir.path());
    store.write(&left).unwrap();

    let (mut again, mut rx) = App::for_testing();
    again
        .start_windows(start(store.clone(), store.read(), None))
        .await;
    // The conversation comes back through the command line's resume
    // (`run_tui`); here each app has its own, so the arrangement is
    // compared without it.
    let arrangement = |mut state: WindowState| {
        for tab in &mut state.tabs {
            for pane in &mut tab.panes {
                pane.conversation = None;
            }
        }
        state
    };
    assert_eq!(arrangement(again.window_state()), arrangement(left.clone()));
    assert_eq!(
        left.conversation(),
        Some(app.sessions.active_id.as_str()),
        "the chat pane's conversation is kept"
    );
    assert_eq!(again.focused_view_name(), "changes");
    assert!(rx.try_recv().is_err(), "nothing was sent to the agent");
}

/// RST-9: a layout the command line names comes first, then the one
/// `tui.windows.start` names, then the window state.
#[tokio::test]
async fn the_command_line_then_the_configuration_then_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let (mut left, _rx) = App::for_testing();
    left.apply_layout("oversee").await;
    store.write(&left.window_state()).unwrap();

    let (mut app, _rx) = App::for_testing();
    app.tui_config.windows.start = "work".into();
    app.start_windows(start(store.clone(), store.read(), Some("review")))
        .await;
    assert_eq!(names(&app), ["chat", "changes", "work"], "--layout");

    let (mut app, _rx) = App::for_testing();
    app.tui_config.windows.start = "work".into();
    app.start_windows(start(store.clone(), store.read(), None))
        .await;
    assert_eq!(names(&app), ["chat", "work"], "tui.windows.start");

    let (mut app, _rx) = App::for_testing();
    app.start_windows(start(store.clone(), store.read(), None))
        .await;
    assert_eq!(names(&app), ["chat", "work", "attention"], "the state");
}

/// RST-10, RST-12, RST-8: a conversation the command line asks for takes a
/// chat pane, opened when the arrangement has none; a conversation that is
/// gone, and a state that cannot be used, are each said in one line.
#[tokio::test]
async fn the_asked_conversation_has_focus_and_what_is_not_restored_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let (mut left, _rx) = App::for_testing();
    left.dispatch_action(Action::OpenWork).await;
    left.dispatch_action(Action::PaneToNewTab).await;
    let mut state = left.window_state();
    state.tabs.remove(0);
    state.shown = 0;

    let (mut app, _rx) = App::for_testing();
    app.start_windows(WindowsStart {
        conversation_asked: true,
        missing: 2,
        ..start(store.clone(), Ok(Some(state)), None)
    })
    .await;
    assert!(app.chat_has_focus(), "a chat pane opened, with focus");
    assert!(toasted(
        &app,
        "2 conversations of the last layout are not here any more"
    ));

    let (mut app, _rx) = App::for_testing();
    app.start_windows(start(
        store,
        Err("the last layout is not whole".into()),
        None,
    ))
    .await;
    assert!(toasted(&app, "the last layout is not whole"));
    assert_eq!(names(&app), ["chat"]);
}

/// RST-1, LAY-10: the state is written on exit with the windows as they
/// are, and only the state: no named layout goes into the state directory.
#[tokio::test]
async fn exit_writes_the_state_and_no_named_layout() {
    let dir = tempfile::tempdir().unwrap();
    let store = store(dir.path());
    let (mut app, _rx) = App::for_testing();
    app.tui_config.windows.layouts.insert(
        "mine".into(),
        serde_yaml::from_str("row: [{ view: chat }, { view: changes }]").unwrap(),
    );
    app.start_windows(start(store.clone(), Ok(None), None))
        .await;
    app.apply_layout("mine").await;
    app.save_windows_on_exit().await;
    assert_eq!(store.read().unwrap(), Some(app.window_state()));
    let mut files: Vec<String> = std::fs::read_dir(store.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(files, [".gitignore", "windows.json"]);
    let text = std::fs::read_to_string(store.dir().join("windows.json")).unwrap();
    assert!(
        !text.contains("mine") && !text.contains("layouts"),
        "{text}"
    );
}
