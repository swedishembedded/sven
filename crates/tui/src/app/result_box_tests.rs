// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for boxes of long tool results (SL-SPEC-012 section 14.6,
//! VER-W20): a result of 1,000 lines is a box of `result_lines` rows with
//! its count and a scrollbar, ASCII when asked; the wheel over it scrolls
//! it and, at its end, the transcript; the keys of the `result` scope move
//! in it, copy it and leave it; a running tool's box follows its end until
//! the person scrolls it; the scrollbar is not in a copy.
//!
//! Swedish Embedded AB implements solutions for reading what coding agents
//! run, for its clients. If your team needs expertise in terminal
//! interfaces for agent runtimes then you can procure our services by
//! sending an email to info@swedishembedded.com.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use sven_machines::AgentEvent;
use sven_vocab::ToolCall;

use crate::app::App;

fn output(n: usize) -> String {
    (0..n)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

async fn started(app: &mut App) {
    event(
        app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: "c1".into(),
            name: "shell".into(),
            args: serde_json::json!({ "shell_command": "seq 1000" }),
        }),
    )
    .await;
}

/// The tool `c1` with `lines` lines of output, expanded, focus on it in
/// the transcript.
async fn long_result(lines: usize) -> App {
    let (mut app, _rx) = App::for_testing();
    started(&mut app).await;
    event(
        &mut app,
        AgentEvent::ToolCallFinished {
            call_id: "c1".into(),
            tool_name: "shell".into(),
            output: output(lines),
            is_error: false,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
    expand(&mut app);
    app
}

fn expand(app: &mut App) {
    let at = app
        .chat
        .segments()
        .iter()
        .position(|s| {
            matches!(s, crate::chat::segment::ChatSegment::Message(m)
            if matches!(&m.content, sven_model::MessageContent::ToolCall { .. }))
        })
        .expect("the call");
    app.chat.set_expand_level(at, 1);
    app.chat.focus_segment(at);
    app.ui.focus = crate::ui::FocusPane::Chat;
    app.build_display_from_segments();
}

fn rows(app: &mut App) -> Vec<String> {
    app.screen_text(100, 40)
        .lines()
        .map(str::to_string)
        .collect()
}

async fn key(app: &mut App, code: KeyCode) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        .await;
}

/// TBX-1, TBX-5: a box of 12 rows, its count in its top rule, a scrollbar
/// column; with ASCII borders the scrollbar is `|` and `#`. A short result
/// is drawn whole, with no box.
#[tokio::test]
async fn a_long_result_is_a_box_with_its_count_and_a_scrollbar() {
    let mut app = long_result(1000).await;
    let screen = rows(&mut app);
    let top = screen
        .iter()
        .position(|r| r.contains("result · 1,000 lines"))
        .unwrap_or_else(|| panic!("the count:\n{}", screen.join("\n")));
    let inside: Vec<&String> = screen[top + 1..=top + 12].iter().collect();
    assert!(
        inside[0].contains("line 0") && inside[11].contains("line 11"),
        "{inside:?}"
    );
    assert!(!screen[top + 13].contains("line 12"), "12 rows");
    assert!(
        inside[0].trim_end().ends_with('█'),
        "the thumb at the top: {:?}",
        inside[0]
    );

    app.tui_config.ascii_borders = true;
    app.build_display_from_segments();
    let screen = rows(&mut app);
    let top = screen
        .iter()
        .position(|r| r.contains("result · 1,000 lines"))
        .unwrap();
    assert!(
        screen[top + 1].trim_end().ends_with('#'),
        "{}",
        screen[top + 1]
    );
    assert!(
        screen[top + 12].trim_end().ends_with('|'),
        "{}",
        screen[top + 12]
    );

    let mut short = long_result(5).await;
    let screen = rows(&mut short).join("\n");
    assert!(
        screen.contains("line 4") && !screen.contains("result ·"),
        "{screen}"
    );
}

/// TBX-2: the wheel over the box scrolls the box; at its end the transcript.
#[tokio::test]
async fn the_wheel_scrolls_the_box_then_the_transcript() {
    let mut app = long_result(30).await;
    let screen = rows(&mut app);
    let top = screen
        .iter()
        .position(|r| r.contains("result · 30 lines"))
        .unwrap();
    let wheel = |kind| {
        Event::Mouse(MouseEvent {
            kind,
            column: 10,
            row: u16::try_from(top + 3).unwrap(),
            modifiers: KeyModifiers::NONE,
        })
    };
    app.handle_term_event(wheel(MouseEventKind::ScrollDown))
        .await;
    assert_eq!(app.chat.result_offset("c1"), 3, "three lines a notch");
    for _ in 0..10 {
        app.handle_term_event(wheel(MouseEventKind::ScrollDown))
            .await;
    }
    assert_eq!(app.chat.result_offset("c1"), 18, "held at its end");
    let transcript = app.chat.scroll_offset;
    app.handle_term_event(wheel(MouseEventKind::ScrollUp)).await;
    assert_eq!(app.chat.result_offset("c1"), 15);
    assert_eq!(app.chat.scroll_offset, transcript, "the box took it");
}

/// TBX-3: `l` enters the box, `j` and `G` move in it, `y` copies the whole
/// result, `Esc` leaves.
#[tokio::test]
async fn the_keys_of_the_result_scope_move_copy_and_leave() {
    let mut app = long_result(100).await;
    key(&mut app, KeyCode::Char('l')).await;
    assert!(app.chat.in_box.is_some(), "in the box");
    key(&mut app, KeyCode::Char('j')).await;
    assert_eq!(app.chat.result_offset("c1"), 1);
    key(&mut app, KeyCode::Char('G')).await;
    assert_eq!(app.chat.result_offset("c1"), 88);
    key(&mut app, KeyCode::Char('y')).await;
    assert_eq!(
        app.clipboard_log.last(),
        Some(&crate::app::chat_ops::osc52_sequence(&output(100), false)),
        "the whole result"
    );
    key(&mut app, KeyCode::Esc).await;
    assert!(app.chat.in_box.is_none(), "left the box");
}

/// TBX-4: a running tool's box follows its end; once the person scrolls
/// it, it stays where they put it.
#[tokio::test]
async fn a_running_box_follows_its_end_until_scrolled() {
    let (mut app, _rx) = App::for_testing();
    started(&mut app).await;
    app.chat
        .tool_streaming_content
        .insert("c1".into(), output(40));
    expand(&mut app);
    let screen = rows(&mut app).join("\n");
    assert!(
        screen.contains("line 39") && !screen.contains("line 27 "),
        "{screen}"
    );
    app.chat.scroll_result("c1", -5);
    app.chat
        .tool_streaming_content
        .insert("c1".into(), output(60));
    app.build_display_from_segments();
    let screen = rows(&mut app).join("\n");
    assert!(
        !screen.contains("line 59"),
        "it stays where it was put:\n{screen}"
    );
}

/// TBX-5: a copy of a selection over the box has no scrollbar in it.
#[tokio::test]
async fn the_scrollbar_is_not_in_a_copy() {
    let mut app = long_result(1000).await;
    rows(&mut app);
    let first = app
        .chat
        .lines
        .iter()
        .position(|l| l.to_string().contains("line 0"))
        .unwrap();
    app.chat.selection_anchor = Some((first, 0));
    app.chat.selection_end = Some((first + 2, 200));
    let text = app.chat_selection_text().unwrap();
    assert!(!text.contains('█') && !text.contains('│'), "{text:?}");
    assert!(text.contains("line 2"), "{text:?}");
}
