// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the borders under the mouse (SL-SPEC-012 MOU-2, MOU-3): a
//! drag on the column between panes side by side, or on the title rule of
//! a pane under another, moves that border with the pointer and stops at
//! the minimum sizes; a click on a title rule zooms the pane, a second ends
//! the zoom.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::app::App;
use crate::keys::Action;
use crate::windows::PaneId;

async fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.handle_term_event(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
    .await;
}

async fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), from.0, from.1).await;
    mouse(app, MouseEventKind::Drag(MouseButton::Left), to.0, to.1).await;
    mouse(app, MouseEventKind::Up(MouseButton::Left), to.0, to.1).await;
}

fn rect_of(app: &App, id: PaneId) -> Rect {
    app.tab
        .arrange(app.ui.tab_area)
        .panes
        .into_iter()
        .find(|(p, _, _)| *p == id)
        .map(|(_, r, _)| r)
        .expect("drawn")
}

/// MOU-3: a drag on the separator column moves the border with the pointer,
/// and stops at the minimum size of the pane it shrinks.
#[tokio::test]
async fn a_drag_on_the_separator_moves_the_border() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenWork).await;
    app.screen_text(160, 40);
    let work = app.tab.find("work").unwrap();
    let before = rect_of(&app, work);
    let separator = app.tab.arrange(app.ui.tab_area).separators[0];
    let y = separator.y + 5;
    drag(&mut app, (separator.x, y), (separator.x + 6, y)).await;
    let after = rect_of(&app, work);
    assert_eq!(after.width, before.width - 6, "{before:?} -> {after:?}");
    assert_eq!(after.x, before.x + 6);

    let separator = app.tab.arrange(app.ui.tab_area).separators[0];
    drag(&mut app, (separator.x, y), (159, y)).await;
    let (min_cols, _) = app.tab.pane(work).unwrap().view.min_size();
    assert_eq!(rect_of(&app, work).width, min_cols, "stops at the minimum");
}

/// MOU-3, MOU-2: a drag on the title rule of the lower of two stacked panes
/// moves the border between them; a click on a title rule zooms that pane
/// and a second click ends the zoom.
#[tokio::test]
async fn a_title_rule_is_a_border_to_drag_and_a_click_zooms() {
    let (mut app, _rx) = App::for_testing();
    app.dispatch_action(Action::OpenWork).await;
    app.dispatch_action(Action::SplitStacked).await;
    app.screen_text(160, 40);
    let lower = app.focused_pane();
    let before = rect_of(&app, lower);
    drag(
        &mut app,
        (before.x + 4, before.y),
        (before.x + 4, before.y - 3),
    )
    .await;
    let after = rect_of(&app, lower);
    assert_eq!(after.height, before.height + 3, "{before:?} -> {after:?}");
    assert!(!app.tab.zoomed(), "a drag is not a click");

    let chat = app.chat_pane().unwrap();
    let title = rect_of(&app, chat);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        title.x + 2,
        title.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        title.x + 2,
        title.y,
    )
    .await;
    assert!(app.tab.zoomed() && app.chat_has_focus(), "a click zooms");
    assert!(
        app.screen_text(160, 40).contains("[Z]"),
        "the rule says so (WIN-8)"
    );
    let title = rect_of(&app, chat);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        title.x + 2,
        title.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        title.x + 2,
        title.y,
    )
    .await;
    assert!(!app.tab.zoomed(), "a second click ends it");
}
