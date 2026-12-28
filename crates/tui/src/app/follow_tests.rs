// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the selection that follows (SL-SPEC-012 section 12,
//! VER-W7): a step selected in the work view moves the chat to its first
//! tool call and filters the changes view to the files it changed; a call
//! selected in the chat puts the work view on its step; a pinned pane keeps
//! what it shows; new entries do not change the selection, and a view that
//! follows publishes nothing in return.
//!
//! Swedish Embedded AB implements solutions for following the work of
//! autonomous agents across every surface, for its clients. If your team
//! needs expertise in terminal interfaces for agent runtimes then you can
//! procure our services by sending an email to info@swedishembedded.com.

use crate::chat::segment::ChatSegment;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use sven_interaction::actions::Selection;
use sven_machines::AgentEvent;
use sven_model::{MessageContent, Role};
use sven_vocab::harness::HarnessEvent;
use sven_vocab::ToolCall;

use crate::app::App;
use crate::keys::Action;
use crate::ui::changes_view::{ChangesState, FileDiff};

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

async fn harness(app: &mut App, event: HarnessEvent) {
    self::event(
        app,
        AgentEvent::Harness {
            run_id: "r1".into(),
            event,
        },
    )
    .await;
}

async fn edit(app: &mut App, id: &str, path: &str) {
    event(
        app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: id.into(),
            name: "edit_file".into(),
            args: serde_json::json!({ "path": path }),
        }),
    )
    .await;
    event(
        app,
        AgentEvent::ToolCallFinished {
            call_id: id.into(),
            tool_name: "edit_file".into(),
            output: "ok".into(),
            is_error: false,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
}

async fn key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, mods)))
        .await;
}

fn file(path: &str) -> FileDiff {
    FileDiff {
        path: path.into(),
        added: 1,
        removed: 0,
        reviewed: false,
        hunks: Vec::new(),
        note: Some("no diff in the test".into()),
    }
}

/// A run whose step `implement` changed `src/i2c.c` and whose step
/// `unit-tests` changed `tests/i2c.c`, with the chat, the changes view and
/// the work view open, focus on the work view.
async fn reviewing() -> App {
    let (mut app, _rx) = App::for_testing();
    harness(
        &mut app,
        HarnessEvent::Started {
            plan_digest: "p".into(),
            bundle_digest: None,
            input_digest: "i".into(),
        },
    )
    .await;
    for (step, call, path) in [
        ("implement", "c1", "src/i2c.c"),
        ("unit-tests", "c2", "tests/i2c.c"),
    ] {
        harness(
            &mut app,
            HarnessEvent::StepStarted {
                step: step.into(),
                primitive: "agent".into(),
            },
        )
        .await;
        edit(&mut app, call, path).await;
        harness(
            &mut app,
            HarnessEvent::StepCompleted {
                step: step.into(),
                call_id: None,
                duration_ms: 1000,
            },
        )
        .await;
    }
    app.open_with(crate::views::changes::ChangesView::showing(ChangesState {
        files: vec![file("src/i2c.c"), file("tests/i2c.c")],
        ..ChangesState::default()
    }));
    app.dispatch_action(Action::OpenWork).await;
    app.screen_text(160, 45);
    assert_eq!(app.focused_view_name(), "work");
    app
}

/// Moves the work view's cursor, as the person does, onto the row whose
/// label names `step`.
async fn select_step(app: &mut App, step: &str) {
    for _ in 0..20 {
        let on = app
            .with_pane(app.focused_pane(), |v, cx| v.selection(cx))
            .flatten();
        if matches!(&on, Some(Selection::Step { key }) if key.step == step) {
            return;
        }
        key(app, KeyCode::Char('j'), KeyModifiers::NONE).await;
    }
    panic!("no row of step {step}");
}

fn highlighted_call(app: &App) -> Option<String> {
    let index = app.chat.focused_segment()?;
    match app.chat.segments().get(index)? {
        ChatSegment::Message(m) if m.role == Role::Assistant => match &m.content {
            MessageContent::ToolCall { tool_call_id, .. } => Some(tool_call_id.clone()),
            _ => None,
        },
        _ => None,
    }
}

fn changes_shown(app: &App) -> Vec<String> {
    app.view_named("changes").expect("the changes view").probe()
}

/// SEL-2, SEL-3, VER-W7: a step selected in the work view moves the chat to
/// its first tool call and shows the files it changed in the changes view.
#[tokio::test]
async fn a_step_selected_in_the_work_view_moves_the_chat_and_filters_the_changes() {
    let mut app = reviewing().await;
    select_step(&mut app, "implement").await;
    assert_eq!(highlighted_call(&app).as_deref(), Some("c1"));
    assert_eq!(changes_shown(&app), ["src/i2c.c"]);
    assert_eq!(app.focused_view_name(), "work", "follow moves no focus");

    select_step(&mut app, "unit-tests").await;
    assert_eq!(highlighted_call(&app).as_deref(), Some("c2"));
    assert_eq!(changes_shown(&app), ["tests/i2c.c"]);
}

/// SEL-3, SEL-5: a call selected in the chat puts the work view's cursor
/// on its step; the work view, following, publishes nothing in return.
#[tokio::test]
async fn a_call_selected_in_the_chat_puts_the_work_view_on_its_step() {
    let mut app = reviewing().await;
    select_step(&mut app, "unit-tests").await;
    // To the chat's transcript, and the highlight up to the first call.
    app.dispatch_action(Action::FocusLastPane).await;
    while !app.chat_has_focus() {
        app.dispatch_action(Action::FocusNextPane).await;
    }
    app.ui.focus = crate::ui::FocusPane::Chat;
    while highlighted_call(&app).as_deref() != Some("c1") {
        let before = app.chat.focused_segment();
        key(&mut app, KeyCode::Char('k'), KeyModifiers::NONE).await;
        assert_ne!(app.chat.focused_segment(), before, "the highlight moves");
    }
    assert_eq!(
        app.tab.subject(),
        Some(&Selection::Tool {
            call_id: "c1".into()
        })
    );
    let work = app.tab.find("work").expect("the work view");
    let on = app.with_pane(work, |v, cx| v.selection(cx)).flatten();
    assert!(
        matches!(&on, Some(Selection::Step { key }) if key.step == "implement"),
        "{on:?}"
    );
    assert_eq!(changes_shown(&app), ["src/i2c.c"], "the call's file");
    assert_eq!(
        app.tab.subject(),
        Some(&Selection::Tool {
            call_id: "c1".into()
        }),
        "the views that followed published nothing"
    );
}

/// SEL-4: a pinned pane keeps what it shows and its title says so;
/// unpinning shows the subject at once.
#[tokio::test]
async fn a_pinned_pane_keeps_what_it_shows() {
    let mut app = reviewing().await;
    select_step(&mut app, "implement").await;
    let changes = app.tab.find("changes").expect("the changes view");
    let work = app.focused_pane();
    app.tab.set_focus(changes);
    app.dispatch_action(Action::PinPane).await;
    assert!(app.screen_text(160, 45).contains("pinned"));
    app.tab.set_focus(work);
    select_step(&mut app, "unit-tests").await;
    assert_eq!(changes_shown(&app), ["src/i2c.c"], "pinned, it stays");

    app.tab.set_focus(changes);
    app.dispatch_action(Action::PinPane).await;
    assert_eq!(changes_shown(&app), ["tests/i2c.c"], "unpinned, it follows");
}

/// SEL-1: new entries do not change the subject; SEL-6: with
/// `tui.windows.follow: false` no pane follows.
#[tokio::test]
async fn new_entries_leave_the_selection_and_follow_can_be_turned_off() {
    let mut app = reviewing().await;
    select_step(&mut app, "implement").await;
    let subject = app.tab.subject().cloned();
    edit(&mut app, "c3", "src/new.c").await;
    assert_eq!(app.tab.subject().cloned(), subject);

    app.tui_config.windows.follow = false;
    select_step(&mut app, "unit-tests").await;
    assert_eq!(changes_shown(&app), ["src/i2c.c"], "nothing follows");
    assert_eq!(highlighted_call(&app).as_deref(), Some("c1"));
}
