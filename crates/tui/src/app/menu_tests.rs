// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the menu (SL-SPEC-012 section 14.5, VER-W19): on a model
//! turn of text, thinking and two tool calls the chat's menu copies the
//! response as the model wrote it and nothing else, as text with no
//! markdown mark, with its tool calls, and as the ATIF of that turn equal to
//! the turn in the export of the whole conversation; it opens by a right
//! click and by its key with the same entries, and `Esc` or a click outside
//! closes it. A view gives its own menu, and a selection has one.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use sven_machines::AgentEvent;
use sven_vocab::ToolCall;

use crate::app::chat_ops::osc52_sequence;
use crate::app::App;
use crate::keys::Action;

const ANSWER: &str = "Here is **bold** and `code`:\n\n- one\n- two";

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

async fn tool(app: &mut App, id: &str, path: &str, output: &str) {
    event(
        app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: id.into(),
            name: "read_file".into(),
            args: serde_json::json!({ "path": path }),
        }),
    )
    .await;
    event(
        app,
        AgentEvent::ToolCallFinished {
            call_id: id.into(),
            tool_name: "read_file".into(),
            output: output.into(),
            is_error: false,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
}

/// A turn: the person asks; the model thinks, writes, reads two files and
/// writes again. The highlight is on the first answer.
async fn turn() -> App {
    let (mut app, _rx) = App::for_testing();
    event(
        &mut app,
        AgentEvent::UserMessage("read the two files".into()),
    )
    .await;
    event(
        &mut app,
        AgentEvent::ThinkingComplete("which file first".into()),
    )
    .await;
    event(&mut app, AgentEvent::TextComplete(ANSWER.into())).await;
    tool(&mut app, "c1", "a.rs", "fn a() {}").await;
    tool(&mut app, "c2", "b.rs", "fn b() {}").await;
    event(&mut app, AgentEvent::TextComplete("Done.".into())).await;
    event(&mut app, AgentEvent::TurnComplete).await;
    app.build_display_from_segments();
    let answer = app
        .chat
        .segments()
        .iter()
        .position(|s| {
            matches!(s, crate::chat::segment::ChatSegment::Message(m)
            if matches!(&m.content, sven_model::MessageContent::Text(t) if t == ANSWER))
        })
        .expect("the answer");
    app.chat.focus_segment(answer);
    app.ui.focus = crate::ui::FocusPane::Chat;
    app.screen_text(120, 40);
    app
}

fn words(app: &App) -> Vec<String> {
    app.ui
        .menu
        .as_ref()
        .expect("a menu is open")
        .entries
        .iter()
        .map(|(e, _)| e.words.clone())
        .collect()
}

async fn choose(app: &mut App, words: &str) -> String {
    app.dispatch_action(Action::OpenMenu).await;
    let index = self::words(app)
        .iter()
        .position(|w| w == words)
        .unwrap_or_else(|| panic!("no entry {words}"));
    for _ in 0..index {
        app.handle_term_event(Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)))
            .await;
    }
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )))
    .await;
    assert!(app.ui.menu.is_none(), "choosing closes it");
    app.clipboard_log.last().cloned().unwrap_or_default()
}

/// MNU-4, MNU-5, VER-W19: the entries of a model turn, in order, and what
/// each copies.
#[tokio::test]
async fn the_menu_of_a_model_turn_copies_it_as_written() {
    let mut app = turn().await;
    app.dispatch_action(Action::OpenMenu).await;
    assert_eq!(
        words(&app),
        [
            "Copy response as markdown",
            "Copy response as text",
            "Copy turn with tool calls",
            "Copy turn as ATIF",
            "Open in the viewer",
        ]
    );
    app.handle_term_event(Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)))
        .await;
    assert!(app.ui.menu.is_none(), "Esc closes it");

    let markdown = choose(&mut app, "Copy response as markdown").await;
    assert_eq!(
        markdown,
        osc52_sequence(&format!("{ANSWER}\n\nDone."), false)
    );

    let text = choose(&mut app, "Copy response as text").await;
    assert_eq!(
        text,
        osc52_sequence("Here is bold and code:\n\n- one\n- two\n\nDone.", false)
    );

    let with_calls = choose(&mut app, "Copy turn with tool calls").await;
    let decoded = decode(&with_calls);
    assert!(
        decoded.contains("read_file") && decoded.contains("\"a.rs\""),
        "{decoded}"
    );
    assert!(decoded.contains("fn b() {}") && !decoded.contains("which file first"));

    let atif = decode(&choose(&mut app, "Copy turn as ATIF").await);
    let whole = serde_json::to_value(app.active_session_trajectory()).unwrap();
    let steps: Vec<serde_json::Value> = serde_json::from_str(&atif).expect("ATIF steps");
    let all = whole["steps"].as_array().unwrap();
    let first = all
        .iter()
        .position(|s| s == &steps[0])
        .expect("the turn's first step is in the whole export");
    assert_eq!(&all[first..first + steps.len()], steps.as_slice());
    assert!(steps.iter().all(|s| s["source"] == "agent"), "{atif}");
}

/// MNU-1, MNU-2, MNU-3: a right click opens the same menu as the key, and
/// a click outside closes it; a click on an entry chooses it.
#[tokio::test]
async fn a_right_click_opens_the_same_menu_and_a_click_outside_closes_it() {
    let mut app = turn().await;
    app.dispatch_action(Action::OpenMenu).await;
    let by_key = words(&app);
    app.ui.menu = None;
    let (x, y) = app.highlighted_item_cell().expect("the answer is drawn");
    let click = |kind, column, row| {
        Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    app.handle_term_event(click(MouseEventKind::Down(MouseButton::Right), x, y))
        .await;
    assert_eq!(words(&app), by_key, "the same entries");
    app.handle_term_event(click(MouseEventKind::Down(MouseButton::Left), 0, 39))
        .await;
    assert!(app.ui.menu.is_none(), "a click outside closes it");

    app.dispatch_action(Action::OpenMenu).await;
    let rect = app.ui.menu.as_ref().unwrap().rect;
    app.handle_term_event(click(
        MouseEventKind::Down(MouseButton::Left),
        rect.x + 2,
        rect.y + 1,
    ))
    .await;
    assert!(app.ui.menu.is_none());
    assert_eq!(
        app.clipboard_log.last(),
        Some(&osc52_sequence(&format!("{ANSWER}\n\nDone."), false)),
        "the first entry was chosen"
    );
}

/// MNU-6: the changes view gives its own menu: the path, the diff, the
/// editor.
#[tokio::test]
async fn the_changes_view_has_its_own_menu() {
    let (mut app, _rx) = App::for_testing();
    let (hunks, added, removed) = crate::app::changes::parse_diff(
        "@@ -1,2 +1,2 @@\n fn main() {\n-    old();\n+    new();\n",
    );
    app.open_with(crate::views::changes::ChangesView::showing(
        crate::ui::changes_view::ChangesState {
            files: vec![crate::ui::changes_view::FileDiff {
                path: "src/main.rs".into(),
                added,
                removed,
                reviewed: false,
                hunks,
                note: None,
            }],
            ..Default::default()
        },
    ));
    app.dispatch_action(Action::OpenMenu).await;
    assert_eq!(words(&app), ["Copy path", "Copy diff", "Open in editor"]);
    let path = choose(&mut app, "Copy path").await;
    assert_eq!(path, osc52_sequence("src/main.rs", false));
    let diff = decode(&choose(&mut app, "Copy diff").await);
    assert!(
        diff.starts_with("@@ -1,2 +1,2 @@\n fn main() {\n-    old();"),
        "{diff}"
    );
}

/// The text an OSC 52 sequence carries.
fn decode(sequence: &str) -> String {
    let body = sequence
        .trim_start_matches("\u{1b}]52;c;")
        .trim_end_matches('\u{7}');
    let bytes =
        base64::Engine::decode(&base64::engine::general_purpose::STANDARD, body).expect("base64");
    String::from_utf8(bytes).expect("utf-8")
}
