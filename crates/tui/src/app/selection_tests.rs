// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for selection and copy in a pane (SL-SPEC-012 sections 14.2
//! to 14.4, VER-W16 to VER-W18): a drag selects in the one text area where
//! it began and copies its text on release; held beyond the area's edge it
//! scrolls the area on each tick, which the test owns; a copy goes to the
//! terminal in tmux's form inside tmux, and one too large is not sent.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

use crate::app::chat_ops::osc52_sequence;
use crate::app::App;
use crate::pager::PagerOverlay;
use crate::views::viewer::ViewerView;

async fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.handle_term_event(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
    .await;
}

/// An app showing a document of `lines` in the viewer, beside the chat,
/// drawn at 120 x 30 so the panes have their places.
async fn with_document(lines: &[&str]) -> App {
    let (mut app, _rx) = App::for_testing();
    let mut pager = PagerOverlay::with_title(
        lines
            .iter()
            .map(|l| ratatui::text::Line::from((*l).to_string()))
            .collect(),
        "DOC",
    );
    pager.scroll_to_line(0);
    app.open_with(ViewerView::document(pager));
    app.screen_text(120, 30);
    app
}

/// The content rectangle of the viewer's pane.
fn viewer_content(app: &App) -> ratatui::layout::Rect {
    let id = app.tab.find("viewer").expect("the viewer is open");
    let rect = app
        .tab
        .arrange(app.ui.tab_area)
        .panes
        .into_iter()
        .find(|(p, _, _)| *p == id)
        .map(|(_, r, _)| r)
        .expect("its rectangle");
    ratatui::layout::Rect {
        y: rect.y + 1,
        height: rect.height - 1,
        ..rect
    }
}

/// SLC-1, SLC-3, TXT-2, CPY-1: a drag in the viewer selects from where it
/// began, a drag beyond the pane selects to the area's edge and not into the
/// chat, and the release copies the text of the lines, cut at the ends.
#[tokio::test]
async fn a_drag_selects_in_its_pane_and_the_release_copies_the_text() {
    let mut app = with_document(&["first line of the document", "second line", "third line"]).await;
    let area = viewer_content(&app);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x + 6,
        area.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 6,
        area.y + 1,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 6,
        area.y + 1,
    )
    .await;
    let copied = app.clipboard_log.last().expect("the release copied");
    assert_eq!(
        copied,
        &osc52_sequence("line of the document\nsecond", false)
    );
    assert!(app.ui.selection.is_some(), "the selection stays shown");
    let screen = app.screen_text(120, 30);
    assert!(screen.contains("first line"), "{screen}");

    // A drag that leaves the pane for the chat stops at the viewer's edge.
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y + 1,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        0,
        area.y + 1,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 40,
        area.y + 2,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 40,
        area.y + 2,
    )
    .await;
    assert_eq!(
        app.clipboard_log.last().expect("copied"),
        &osc52_sequence("second line\nthird line", false),
        "only the viewer's text"
    );

    // A press and a release at one place copies nothing.
    let before = app.clipboard_log.len();
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x + 2,
        area.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 2,
        area.y,
    )
    .await;
    assert_eq!(app.clipboard_log.len(), before);
}

/// SLC-2, VER-W17: a pointer held below the area scrolls it one line on each
/// tick, three when more than two rows beyond, the selection following; the
/// release ends it, and no tick scrolls without a drag at an edge.
#[tokio::test]
async fn a_selection_held_below_the_area_scrolls_it_on_each_tick() {
    let lines: Vec<String> = (0..200).map(|i| format!("line {i}")).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let mut app = with_document(&refs).await;
    let area = viewer_content(&app);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 3,
        area.y + area.height,
    )
    .await;
    assert_eq!(app.ui.selection_edge, Some(1), "one line a tick just below");
    let first_end = app.ui.selection.unwrap().end.line;
    app.selection_tick();
    app.selection_tick();
    assert_eq!(
        app.ui.selection.unwrap().end.line,
        first_end + 2,
        "the end follows two ticks"
    );
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 3,
        area.y + area.height + 5,
    )
    .await;
    assert_eq!(
        app.ui.selection_edge,
        Some(3),
        "three lines a tick far below"
    );
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 3,
        area.y + area.height + 5,
    )
    .await;
    assert_eq!(app.ui.selection_edge, None, "the release ends it");
    let end = app.ui.selection.unwrap().end;
    app.selection_tick();
    assert_eq!(app.ui.selection.unwrap().end, end, "no drag, no scroll");
}

/// CPY-2, CPY-3, CPY-4: inside tmux the copy is in tmux's form; a copy
/// larger than the limit is not sent and the toast says so.
#[tokio::test]
async fn a_copy_passes_through_tmux_and_a_large_one_is_not_sent() {
    let (mut app, _rx) = App::for_testing();
    app.in_tmux = true;
    app.copy_text("hello", "the entry");
    let sent = app.clipboard_log.last().expect("sent");
    assert!(sent.starts_with("\x1bPtmux;\x1b\x1b]52;c;"), "{sent:?}");
    assert!(sent.ends_with("\x1b\\"), "{sent:?}");
    assert!(app
        .ui
        .toasts
        .iter()
        .any(|t| t.message.contains("Copied the entry")));

    let before = app.clipboard_log.len();
    let limit = app.tui_config.clipboard.osc52_max;
    assert_eq!(limit, 100_000, "the default");
    app.copy_text(&"x".repeat(limit + 1), "the conversation");
    assert_eq!(app.clipboard_log.len(), before, "nothing is sent");
    assert!(
        app.ui
            .toasts
            .iter()
            .any(|t| t.message.contains("not copied")),
        "the toast says so"
    );
}

/// TXT-1, TXT-2, TXT-3, TXT-4, VER-W16: every registered view but the chat
/// gives its text as text areas that do not overlap; each row drawn shows
/// its line from the area's map onwards, so the marks before it are not in
/// the text, and a drag along a row copies that row's text.
#[tokio::test]
async fn every_view_gives_its_text_and_a_drag_copies_a_row_of_it() {
    use std::collections::BTreeSet;
    let mut covered = BTreeSet::new();
    let mut apps = vec![
        crate::app::demo_shots::release_review().await,
        crate::app::demo_shots::attention().await,
        crate::app::demo_shots::library().await,
        with_document(&["first line of the document", "second line"]).await,
    ];
    for app in &mut apps {
        let buf = app.screen_buffer(160, 45);
        let chat = app.chat_pane();
        let panes: Vec<_> = app
            .tab
            .arrange(app.ui.tab_area)
            .panes
            .into_iter()
            .map(|(p, _, _)| p)
            .filter(|p| Some(*p) != chat)
            .collect();
        for pane in panes {
            let name = app
                .tab
                .pane(pane)
                .map_or(String::new(), |p| p.view.name().to_string());
            let areas = app.text_areas_of(pane);
            assert!(!areas.is_empty(), "{name} gives no text area");
            for (i, a) in areas.iter().enumerate() {
                for b in &areas[i + 1..] {
                    assert!(
                        a.rect.intersection(b.rect).is_empty(),
                        "{name}: areas overlap"
                    );
                }
                let line = a.first;
                let Some(text) = a.lines.get(line) else {
                    continue;
                };
                let x = a.rect.x + a.left(line);
                let shown: String = (x..a.rect.right())
                    .map(|c| buf[(c, a.rect.y)].symbol().to_string())
                    .collect();
                let start: String = text.chars().take(4).collect();
                assert!(
                    shown.starts_with(&start),
                    "{name}: row shows {shown:?}, its text is {text:?}"
                );
            }
            // A drag along the first row of the first area copies its text.
            let a = &areas[0];
            let line = a.first;
            let text = a.lines[line].trim_end().to_string();
            let x = a.rect.x + a.left(line);
            mouse(app, MouseEventKind::Down(MouseButton::Left), x, a.rect.y).await;
            mouse(
                app,
                MouseEventKind::Drag(MouseButton::Left),
                a.rect.right() + 5,
                a.rect.y,
            )
            .await;
            mouse(
                app,
                MouseEventKind::Up(MouseButton::Left),
                a.rect.right() + 5,
                a.rect.y,
            )
            .await;
            assert_eq!(
                app.clipboard_log.last(),
                Some(&osc52_sequence(&text, false)),
                "{name}: the drag copies {text:?}"
            );
            covered.insert(name);
        }
    }
    let registered: BTreeSet<String> = crate::views::registry()
        .specs()
        .iter()
        .map(|s| s.name.to_string())
        .filter(|n| n != "chat")
        .collect();
    assert_eq!(covered, registered, "every registered view is covered");
}

/// SLC-3: a double click selects the word under the pointer and a triple
/// click the line, each copied on release; a press later than the interval
/// starts again from one. `Esc` clears the selection. The test owns the
/// clock.
#[tokio::test(start_paused = true)]
async fn a_double_click_selects_a_word_a_triple_click_the_line_and_esc_clears() {
    use crossterm::event::{KeyCode, KeyEvent};
    let mut app = with_document(&["alpha beta_gamma delta"]).await;
    let area = viewer_content(&app);
    let (x, y) = (area.x + 8, area.y);
    async fn press(app: &mut App, x: u16, y: u16) {
        mouse(app, MouseEventKind::Down(MouseButton::Left), x, y).await;
        mouse(app, MouseEventKind::Up(MouseButton::Left), x, y).await;
    }
    press(&mut app, x, y).await;
    let before = app.clipboard_log.len();
    assert_eq!(before, 0, "one click copies nothing");
    tokio::time::advance(std::time::Duration::from_millis(150)).await;
    press(&mut app, x, y).await;
    assert_eq!(
        app.clipboard_log.last(),
        Some(&osc52_sequence("beta_gamma", false)),
        "a double click copies the word"
    );
    tokio::time::advance(std::time::Duration::from_millis(150)).await;
    press(&mut app, x, y).await;
    assert_eq!(
        app.clipboard_log.last(),
        Some(&osc52_sequence("alpha beta_gamma delta", false)),
        "a triple click copies the line"
    );
    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    let count = app.clipboard_log.len();
    press(&mut app, x, y).await;
    assert_eq!(
        app.clipboard_log.len(),
        count,
        "later, a click is one again"
    );

    tokio::time::advance(std::time::Duration::from_secs(2)).await;
    press(&mut app, x, y).await;
    tokio::time::advance(std::time::Duration::from_millis(100)).await;
    press(&mut app, x, y).await;
    assert!(app.ui.selection.is_some(), "the word stays selected");
    app.handle_term_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
        .await;
    assert!(app.ui.selection.is_none(), "Esc clears it");
}

/// SLC-4: a selection is of positions in the text, so it stays on its words
/// while the area scrolls; when the text under it changes, here the diff of
/// another file, it is cleared.
#[tokio::test]
async fn a_selection_stays_on_its_words_and_goes_with_them() {
    let mut app = crate::app::demo_shots::release_review().await;
    app.screen_buffer(160, 45);
    let pane = app.tab.find("changes").expect("the changes view");
    let diff = app.text_areas_of(pane)[1].clone();
    let y = diff.rect.y + 1;
    let x = diff.rect.x + diff.left(diff.first + 1);
    app.tab.set_focus(pane);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y).await;
    mouse(&mut app, MouseEventKind::Drag(MouseButton::Left), x + 6, y).await;
    mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x + 6, y).await;
    let selected = app.ui.selection.expect("a selection");

    app.with_pane(pane, |v, _| v.scroll_text(1, 1));
    app.screen_buffer(160, 45);
    assert_eq!(
        app.ui.selection,
        Some(selected),
        "a scroll keeps it on its words"
    );

    app.view_action(crate::keys::Action::ModalDown).await;
    app.screen_buffer(160, 45);
    assert_eq!(app.ui.selection, None, "another file's diff clears it");
}

/// VIS-1, VIS-2, VER-W21: in the vim profile `v`, motions and `y` copy the
/// same text as the mouse selecting that range, the character under the
/// cursor held; `V` copies whole lines; `Esc` ends it.
#[tokio::test]
async fn keys_select_the_same_text_as_the_mouse_in_the_vim_profile() {
    use crossterm::event::{KeyCode, KeyEvent};
    let mut app = with_document(&["first line of the document", "second line", "third line"]).await;
    let area = viewer_content(&app);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 4,
        area.y + 1,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 4,
        area.y + 1,
    )
    .await;
    let by_mouse = app.clipboard_log.last().cloned().expect("the mouse copied");
    app.ui.selection = None;

    let press = |c: char| Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    for c in ['v', 'j', 'l', 'l', 'l', 'y'] {
        app.handle_term_event(press(c)).await;
    }
    assert_eq!(app.clipboard_log.last(), Some(&by_mouse), "the same text");
    assert!(app.ui.selection.is_none_or(|s| !s.by_keys), "y ends it");

    for c in ['V', 'j', 'y'] {
        app.handle_term_event(press(c)).await;
    }
    assert_eq!(
        app.clipboard_log.last(),
        Some(&osc52_sequence(
            "first line of the document\nsecond line",
            false
        )),
        "whole lines"
    );
    app.handle_term_event(press('v')).await;
    app.handle_term_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
        .await;
    assert!(app.ui.selection.is_none(), "Esc ends it");
}

/// VIS-1, VIS-2, VER-W21: in the cua profile `Shift` with the arrows
/// selects and `Ctrl+Shift+C` copies the same text as the mouse.
#[tokio::test]
async fn shift_and_the_arrows_select_the_same_text_in_the_cua_profile() {
    use crossterm::event::{KeyCode, KeyEvent};
    let mut app = with_document(&["first line of the document", "second line", "third line"]).await;
    app.keymap = crate::keymap::Keymap::of(crate::keymap::Profile::Cua);
    let area = viewer_content(&app);
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        area.x,
        area.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        area.x + 3,
        area.y + 1,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        area.x + 3,
        area.y + 1,
    )
    .await;
    let by_mouse = app.clipboard_log.last().cloned().expect("the mouse copied");
    app.ui.selection = None;

    let shift = |code| Event::Key(KeyEvent::new(code, KeyModifiers::SHIFT));
    app.handle_term_event(shift(KeyCode::Down)).await;
    for _ in 0..3 {
        app.handle_term_event(shift(KeyCode::Right)).await;
    }
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )))
    .await;
    assert_eq!(app.clipboard_log.last(), Some(&by_mouse), "the same text");
}
