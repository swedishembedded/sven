// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! SL-SPEC-004 VER-4: the terminal's views drawn with the test backend at
//! 80x24, 120x40 and 60x20, compared with the snapshots in `snapshots/`,
//! in colour and with `NO_COLOR` (the same text, no colour in any cell).
//!
//! A view that draws differently writes `<snapshot>.new` beside the
//! snapshot and fails; review it, and move it over the snapshot when the
//! change is meant.

use std::path::PathBuf;

use ratatui::{backend::TestBackend, buffer::Buffer, layout::Rect, style::Color, Terminal};
use sven_machines::AgentEvent;
use sven_vocab::ToolCall;

use crate::app::App;
use crate::keys::Action;

const SIZES: [(u16, u16); 3] = [(80, 24), (120, 40), (60, 20)];

fn draw(app: &mut App, w: u16, h: u16) -> Buffer {
    let layout = app.layout_for(Rect::new(0, 0, w, h));
    app.cache_layout(&layout);
    app.build_display_from_segments();
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|f| app.view(f, &Vec::new(), 0, None))
        .unwrap();
    terminal.backend().buffer().clone()
}

fn text(buf: &Buffer) -> String {
    let area = buf.area;
    (0..area.height)
        .map(|y| {
            let row: String = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
            format!("{}\n", row.trim_end())
        })
        .collect()
}

fn coloured(buf: &Buffer) -> bool {
    buf.content
        .iter()
        .any(|c| c.fg != Color::Reset || c.bg != Color::Reset)
}

/// Draws `app` at every size, in colour and without, against the snapshots
/// named `name`.
fn check(app: &mut App, name: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/app/snapshots");
    let mut failures = Vec::new();
    for (w, h) in SIZES {
        app.no_color = false;
        let colour = draw(app, w, h);
        app.no_color = true;
        let plain = draw(app, w, h);
        app.no_color = false;
        assert!(
            coloured(&colour),
            "{name} {w}x{h}: the colour drawing has colour"
        );
        assert!(
            !coloured(&plain),
            "{name} {w}x{h}: NO_COLOR leaves no colour"
        );
        assert_eq!(
            text(&colour),
            text(&plain),
            "{name} {w}x{h}: NO_COLOR keeps the text"
        );

        let path = dir.join(format!("{name}-{w}x{h}.txt"));
        let got = text(&colour);
        if std::fs::read_to_string(&path).ok().as_deref() != Some(got.as_str()) {
            let new = path.with_extension("txt.new");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&new, &got).unwrap();
            failures.push(new.display().to_string());
        }
    }
    assert!(
        failures.is_empty(),
        "drawn differently; review and move over the snapshot: {failures:#?}"
    );
}

async fn event(app: &mut App, event: AgentEvent) {
    let sid = app.sessions.active_id.clone();
    app.handle_agent_event(sid, event).await;
}

/// A conversation with a message, a finished tool and an answer.
async fn conversation() -> App {
    let (mut app, _rx) = App::for_testing();
    event(
        &mut app,
        AgentEvent::UserMessage("which files are here?".into()),
    )
    .await;
    event(
        &mut app,
        AgentEvent::ToolCallStarted(ToolCall {
            id: "c1".into(),
            name: "list_dir".into(),
            args: serde_json::json!({"path": "."}),
        }),
    )
    .await;
    event(
        &mut app,
        AgentEvent::ToolCallFinished {
            call_id: "c1".into(),
            tool_name: "list_dir".into(),
            output: "README.md\nsrc/".into(),
            is_error: false,
            images: Vec::new(),
            artifacts: Vec::new(),
        },
    )
    .await;
    event(
        &mut app,
        AgentEvent::TextComplete("A README and a source directory.".into()),
    )
    .await;
    event(&mut app, AgentEvent::TurnComplete).await;
    app
}

#[tokio::test]
async fn the_conversation() {
    check(&mut conversation().await, "conversation");
}

#[tokio::test]
async fn the_palette() {
    let mut app = conversation().await;
    app.dispatch_action(Action::OpenPalette).await;
    check(&mut app, "palette");
}

#[tokio::test]
async fn the_work_view() {
    let mut app = conversation().await;
    app.dispatch_action(Action::OpenWork).await;
    check(&mut app, "work");
}

#[tokio::test]
async fn the_attention_view() {
    let mut app = conversation().await;
    event(
        &mut app,
        AgentEvent::Question {
            id: "q1".into(),
            questions: vec!["Which port?".into()],
            link: None,
        },
    )
    .await;
    app.ui.question_modal = None;
    app.dispatch_action(Action::OpenAttention).await;
    check(&mut app, "attention");
}

#[tokio::test]
async fn the_changes_view() {
    let mut app = conversation().await;
    let (hunks, added, removed) = crate::app::changes::parse_diff(
        "@@ -1,2 +1,2 @@\n fn main() {\n-    old();\n+    new();\n",
    );
    app.ui.view = Some(crate::views::changes::ChangesView::showing(
        crate::app::changes::ChangesState {
            files: vec![crate::app::changes::FileDiff {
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
    check(&mut app, "changes");
}

#[tokio::test]
async fn the_library() {
    let mut app = conversation().await;
    let at = chrono::DateTime::parse_from_rfc3339("2026-12-25T10:00:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    let entries = vec![sven_session_store::UnifiedSessionEntry {
        session_id: "s1".into(),
        path: PathBuf::from("/sessions/s1.json"),
        title: "Harbour sensor battery".into(),
        status: sven_session_store::ChatStatus::Active,
        parent_session_id: None,
        usage: None,
        updated_at: at,
        is_legacy: false,
        working_directory: Some("/work/harbour".into()),
        origin: Some("terminal".into()),
        labels: vec!["pilot".into()],
    }];
    app.ui.view = Some(crate::views::library::LibraryView::listing(entries));
    check(&mut app, "library");
}
