// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for selection in the chat (SL-SPEC-012 TXT-1, TXT-3, SLC-1 to
//! SLC-3, VIS-1, VIS-2, TBX-2, TBX-5; VER-W16, VER-W17, VER-W21): the
//! transcript, each box of a long tool result and the input box are text
//! areas of the window system, a box being a hole in the transcript's, so a
//! drag, a double click and the keys of the `select` scope work in the chat
//! as in any view.
//!
//! Swedish Embedded AB implements solutions for reading what coding agents
//! run, for its clients. If your team needs expertise in terminal
//! interfaces for agent runtimes then you can procure our services by
//! sending an email to info@swedishembedded.com.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::app::chat_ops::osc52_sequence;
use crate::app::result_box_tests::{long_result, rows};
use crate::app::App;
use crate::windows::selection::TextArea;

async fn mouse(app: &mut App, kind: MouseEventKind, column: u16, row: u16) {
    app.handle_term_event(Event::Mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
    .await;
}

/// A drag from `from` to `to` (column, row), released at `to`.
async fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), from.0, from.1).await;
    mouse(app, MouseEventKind::Drag(MouseButton::Left), to.0, to.1).await;
    mouse(app, MouseEventKind::Up(MouseButton::Left), to.0, to.1).await;
}

fn areas(app: &mut App) -> Vec<TextArea> {
    let chat = app.chat_pane().expect("the chat pane");
    app.text_areas_of(chat)
}

/// The text copied last, as it was sent to the terminal.
fn copied(app: &App) -> &String {
    app.clipboard_log.last().expect("something was copied")
}

/// TXT-1, TXT-3, SLC-1, TBX-5, VER-W16: the chat gives its transcript, its
/// input box and each box of a long result as areas that do not overlap; a
/// drag across the transcript and over a box copies the transcript without
/// the box's rules, scrollbar and lines (the box is a hole in it); a drag
/// that begins in the box stays in it; a drag along the input box copies its
/// text.
#[tokio::test]
async fn a_box_is_a_hole_in_the_transcript_and_a_text_area_of_its_own() {
    let mut app = long_result(1000).await;
    rows(&mut app);
    let all = areas(&mut app);
    assert_eq!(all.len(), 3, "transcript, input box and one result box");
    let (transcript, boxed) = (&all[0], &all[2]);
    assert!(
        !transcript.contains(boxed.rect.x, boxed.rect.y),
        "a position in the box belongs to the box alone"
    );
    assert_eq!(boxed.lines.len(), 1000, "the whole result, not its rows");
    assert_eq!(boxed.lines[3], "line 3");

    // From the top of the transcript to its last row, over the box.
    let x = transcript.rect.x;
    let bottom = transcript.rect.y + transcript.rect.height - 1;
    drag(&mut app, (x, transcript.rect.y), (x + 90, bottom)).await;
    let sel = app.ui.selection.expect("a selection");
    assert_eq!(sel.area, 0, "in the transcript");
    let areas_now = areas(&mut app);
    let (start, end) = sel.span(&areas_now[0]);
    let text = areas_now[0].text(start, end);
    assert!(text.contains("shell"), "the tool's row: {text:?}");
    for mark in ['┌', '│', '█', '└'] {
        assert!(
            !text.contains(mark),
            "{mark} is no part of the text: {text:?}"
        );
    }
    assert!(
        !text.contains("line 3"),
        "the box's lines are the box's: {text:?}"
    );
    assert_eq!(copied(&app), &osc52_sequence(&text, false));

    // A drag from inside the box to far below stays in the box.
    let (bx, by) = (boxed.rect.x, boxed.rect.y);
    drag(&mut app, (bx, by + 2), (bx + 60, bottom + 3)).await;
    assert_eq!(app.ui.selection.expect("a selection").area, 2, "the box");
    let expected: Vec<String> = (2..12).map(|i| format!("line {i}")).collect();
    assert_eq!(
        copied(&app),
        &osc52_sequence(&expected.join("\n"), false),
        "the box's text alone"
    );

    // The input box is its own area: a drag along it copies its text.
    app.inject_input("hello input");
    rows(&mut app);
    let input = areas(&mut app)[1].clone();
    drag(
        &mut app,
        (input.rect.x, input.rect.y),
        (input.rect.x + 40, input.rect.y),
    )
    .await;
    assert_eq!(copied(&app), &osc52_sequence("hello input", false));
}

/// TXT-2, VER-W16: a line the transcript or the input box wrapped is copied
/// as one line; two real lines are copied as two.
#[tokio::test]
async fn a_wrapped_line_of_the_transcript_and_the_input_box_is_copied_whole() {
    let (mut app, _rx) = App::for_testing();
    let long = (0..60)
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    app.inject_chat_user_message(&long);
    rows(&mut app);
    let transcript = areas(&mut app)[0].clone();
    let width = usize::from(transcript.rect.width);
    assert!(long.len() > 2 * width, "the message wraps on several rows");
    let last = transcript.lines.len() - 1;
    let end = crate::windows::selection::At {
        line: last,
        column: usize::MAX,
    };
    let start = crate::windows::selection::At { line: 0, column: 0 };
    let text = transcript.text(start, end);
    assert!(
        text.lines().any(|l| l.contains(&long)),
        "the message is one line: {text:?}"
    );

    let input_text = format!("{long}\nsecond line");
    app.inject_input(&input_text);
    rows(&mut app);
    let input = areas(&mut app)[1].clone();
    assert!(input.lines.len() >= 3, "wrapped rows: {:?}", input.lines);
    let end = crate::windows::selection::At {
        line: input.lines.len() - 1,
        column: usize::MAX,
    };
    assert_eq!(input.text(start, end), input_text);
}

/// SLC-3, VER-W16: a double click in the transcript selects the word.
#[tokio::test(start_paused = true)]
async fn a_double_click_in_the_transcript_selects_a_word() {
    let (mut app, _rx) = App::for_testing();
    app.inject_chat_user_message("alpha beta_gamma delta");
    rows(&mut app);
    let transcript = areas(&mut app)[0].clone();
    let line = transcript
        .lines
        .iter()
        .position(|l| l.contains("beta_gamma"))
        .expect("the message");
    let y = transcript.rect.y + u16::try_from(line - transcript.first).unwrap();
    let x =
        transcript.rect.x + u16::try_from(transcript.lines[line].find("gamma").unwrap()).unwrap();
    for _ in 0..2 {
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), x, y).await;
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), x, y).await;
        tokio::time::advance(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(copied(&app), &osc52_sequence("beta_gamma", false));
}

/// SLC-2, VER-W17: a pointer held below the transcript scrolls it one line
/// a tick and the selection follows; no tick runs without such a drag.
#[tokio::test]
async fn a_selection_held_below_the_transcript_scrolls_it_on_each_tick() {
    let (mut app, _rx) = App::for_testing();
    for i in 0..60 {
        app.inject_chat_user_message(&format!("message {i}"));
    }
    rows(&mut app);
    app.chat.scroll_offset = 0;
    app.chat.auto_scroll = false;
    rows(&mut app);
    let transcript = areas(&mut app)[0].clone();
    let bottom = transcript.rect.y + transcript.rect.height - 1;
    let x = transcript.rect.x;
    mouse(
        &mut app,
        MouseEventKind::Down(MouseButton::Left),
        x,
        transcript.rect.y,
    )
    .await;
    mouse(
        &mut app,
        MouseEventKind::Drag(MouseButton::Left),
        x + 3,
        bottom + 1,
    )
    .await;
    assert_eq!(app.ui.selection_edge, Some(1), "one line a tick");
    let (offset, end) = (app.chat.scroll_offset, app.ui.selection.unwrap().end.line);
    app.selection_tick();
    app.selection_tick();
    assert_eq!(
        app.chat.scroll_offset,
        offset + 2,
        "the transcript scrolled"
    );
    assert_eq!(
        app.ui.selection.unwrap().end.line,
        end + 2,
        "and the end follows"
    );
    mouse(
        &mut app,
        MouseEventKind::Up(MouseButton::Left),
        x + 3,
        bottom + 1,
    )
    .await;
    assert_eq!(app.ui.selection_edge, None, "the release ends it");
    let at = app.chat.scroll_offset;
    app.selection_tick();
    assert_eq!(app.chat.scroll_offset, at, "no drag, no scroll");
}

/// A chat of messages with the highlight on the first, the transcript in
/// focus, and the screen of it drawn.
fn with_messages() -> App {
    let (mut app, _rx) = App::for_testing();
    for text in ["first line of the text", "second line", "third line"] {
        app.inject_chat_user_message(text);
    }
    app.chat.focus_segment(0);
    app.ui.focus = crate::ui::FocusPane::Chat;
    rows(&mut app);
    app
}

/// The text a drag from (`from_line`, 0) to (`to_line`, `column`) of the
/// transcript copies.
async fn by_mouse(app: &mut App, from_line: usize, to_line: usize, column: u16) -> String {
    let t = areas(app)[0].clone();
    let y = |line: usize| t.rect.y + u16::try_from(line - t.first).unwrap();
    drag(
        app,
        (t.rect.x, y(from_line)),
        (t.rect.x + column, y(to_line)),
    )
    .await;
    let text = copied(app).clone();
    app.ui.selection = None;
    text
}

async fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, modifiers)))
        .await;
}

/// VIS-1, VIS-2, VER-W21: in the vim profile `v`, motions and `y` copy
/// what the mouse copies for the same range, from the highlighted entry.
#[tokio::test]
async fn keys_select_the_same_text_as_the_mouse_in_the_chat_vim_profile() {
    let mut app = with_messages();
    let start = app.focused_item_range().expect("an entry").0;
    let by_mouse = by_mouse(&mut app, start, start + 1, 4).await;
    for c in ['v', 'j', 'l', 'l', 'l', 'y'] {
        press(&mut app, KeyCode::Char(c), KeyModifiers::NONE).await;
    }
    assert_eq!(copied(&app), &by_mouse, "the same text");
    assert!(app.ui.selection.is_none(), "y ends it");
    press(&mut app, KeyCode::Char('v'), KeyModifiers::NONE).await;
    assert!(app.ui.selection.is_some_and(|s| s.by_keys));
    press(&mut app, KeyCode::Esc, KeyModifiers::NONE).await;
    assert!(app.ui.selection.is_none(), "Esc ends it");
}

/// VIS-1, VIS-2, VER-W21: in the cua profile `Shift` with the arrows
/// selects and `Ctrl+Shift+C` copies what the mouse copies.
#[tokio::test]
async fn shift_and_the_arrows_select_the_same_text_in_the_chat_cua_profile() {
    let mut app = with_messages();
    app.keymap = crate::keymap::Keymap::of(crate::keymap::Profile::Cua);
    let start = app.focused_item_range().expect("an entry").0;
    let by_mouse = by_mouse(&mut app, start, start + 1, 1).await;
    press(&mut app, KeyCode::Right, KeyModifiers::SHIFT).await;
    press(&mut app, KeyCode::Down, KeyModifiers::SHIFT).await;
    press(
        &mut app,
        KeyCode::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    )
    .await;
    assert_eq!(copied(&app), &by_mouse, "the same text");
}
