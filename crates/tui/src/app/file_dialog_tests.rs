// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for the file dialog (SL-SPEC-012 section 14.8, VER-W22): over
//! a folder tree the test makes, the dialog navigates by keys and by the
//! mouse, writes a copy too large for the clipboard to a named file, asks
//! before it replaces one, says when a folder cannot be read, and exports a
//! conversation as the same ATIF as the export of every conversation.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use crate::app::App;
use crate::windows::files::Listing;

async fn key(app: &mut App, code: KeyCode) {
    app.handle_term_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        .await;
}

async fn write(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c)).await;
    }
}

fn dialog(app: &App) -> &crate::windows::files::FileDialog {
    &app.ui.files.as_ref().expect("the dialog is open").0
}

/// A tree: `notes/` with `plan.md`, `report.txt`, and a hidden `.cache/`.
fn tree() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("notes")).unwrap();
    std::fs::write(root.path().join("notes/plan.md"), "plan").unwrap();
    std::fs::write(root.path().join("report.txt"), "old").unwrap();
    std::fs::create_dir(root.path().join(".cache")).unwrap();
    root
}

/// CPY-3, FDL-1 to FDL-3: a copy too large opens the two ways to have it;
/// "Write to a file" opens the save dialog in the folder sven started in;
/// the keys go into a folder and back; a new name is written; a name that
/// exists is replaced only after `y`.
#[tokio::test]
async fn a_large_copy_is_written_to_a_file_the_person_names() {
    let root = tree();
    let (mut app, _rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.screen_text(120, 30);
    let text = "x".repeat(app.tui_config.clipboard.osc52_max + 1);
    app.copy_text(&text, "the conversation");
    let menu = app.ui.menu.as_ref().expect("the ways to have it whole");
    assert_eq!(menu.entries[1].0.words, "Write to a file…");
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert_eq!(dialog(&app).dir, root.path());
    assert!(matches!(dialog(&app).listing, Listing::Read(_)));

    // Into notes/ and back: the first row after `..` is the folder.
    while !dialog(&app).name.is_empty() {
        key(&mut app, KeyCode::Backspace).await;
    }
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert_eq!(dialog(&app).dir, root.path().join("notes"));
    key(&mut app, KeyCode::Backspace).await;
    app.settle_background().await;
    assert_eq!(dialog(&app).dir, root.path(), "an empty line goes up");

    write(&mut app, "big.txt").await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert!(app.ui.files.is_none());
    assert_eq!(
        std::fs::read_to_string(root.path().join("big.txt")).unwrap(),
        text
    );

    // A name that exists: asked, and replaced after `y`.
    app.copy_text(&text, "the conversation");
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    while !dialog(&app).name.is_empty() {
        key(&mut app, KeyCode::Backspace).await;
    }
    write(&mut app, "report.txt").await;
    key(&mut app, KeyCode::Enter).await;
    assert!(dialog(&app).replacing.is_some(), "asks before it replaces");
    key(&mut app, KeyCode::Char('y')).await;
    app.settle_background().await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("report.txt")).unwrap(),
        text
    );
}

/// FDL-2, FDL-4: hidden entries show after Alt+.; a click moves the
/// highlight and a click on it chooses; a folder that cannot be read says
/// so and the dialog stays.
#[tokio::test]
async fn the_mouse_chooses_and_an_unreadable_folder_is_said() {
    let root = tree();
    let (mut app, _rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.screen_text(120, 30);
    app.open_file_dialog(
        crate::app::file_dialog::DialogFor::Attach,
        "Attach",
        String::new(),
    );
    app.settle_background().await;
    let shown = |app: &App| -> Vec<String> {
        dialog(app)
            .rows()
            .iter()
            .map(|r| match r {
                crate::windows::files::Row::Up => "..".into(),
                crate::windows::files::Row::Entry(e) => e.name.clone(),
            })
            .collect()
    };
    assert_eq!(shown(&app), ["..", "notes", "report.txt"]);
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('.'),
        KeyModifiers::ALT,
    )))
    .await;
    assert_eq!(shown(&app)[1], ".cache");
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('.'),
        KeyModifiers::ALT,
    )))
    .await;

    let rect = app.file_dialog_rect();
    let click = |row: u16| {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x + 3,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    // The list starts under the border: `..`, notes, report.txt.
    app.handle_term_event(click(rect.y + 3)).await;
    assert_eq!(dialog(&app).selected, 2);
    app.handle_term_event(click(rect.y + 3)).await;
    assert!(
        app.ui.files.is_none(),
        "a click on the highlighted file chooses it"
    );
    assert_eq!(app.input.attachments.len(), 1);
    assert!(app.input.attachments[0].path.ends_with("report.txt"));

    app.open_file_dialog(
        crate::app::file_dialog::DialogFor::Attach,
        "Attach",
        String::new(),
    );
    app.settle_background().await;
    write(&mut app, "missing").await;
    let gone = root.path().join("missing-folder");
    app.ui.files.as_mut().unwrap().0.name.clear();
    app.folder_listed(0, &gone, Listing::Read(vec![]));
    let listing = crate::app::file_dialog::read_folder(&gone);
    assert!(
        matches!(&listing, Listing::Failed(why) if why.contains("cannot be read")),
        "{listing:?}"
    );
}

/// FDL-3, FDL-5: "Export as ATIF" proposes the conversation's title as the
/// file's name and writes the same ATIF as the export of every conversation.
#[tokio::test]
async fn a_conversation_is_exported_as_atif_to_the_file_named() {
    let root = tree();
    let (mut app, _rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.screen_text(120, 30);
    app.handle_agent_event(
        app.sessions.active_id.clone(),
        sven_machines::AgentEvent::UserMessage("release firmware 4.2.0".into()),
    )
    .await;
    app.save_history_sync();
    let id = app.sessions.active_id.as_str().to_string();
    let pane = app.focused_pane();
    app.apply_effects(
        pane,
        vec![crate::windows::view::Effect::ExportConversation {
            id: id.clone(),
            title: "Release: firmware 4.2.0".into(),
        }],
    )
    .await;
    app.settle_background().await;
    assert_eq!(dialog(&app).name, "Release--firmware-4-2-0.atif.json");
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    let written = root.path().join("Release--firmware-4-2-0.atif.json");
    let expected = root.path().join("expected.json");
    sven_session_store::export_session_to(&id, &expected).unwrap();
    assert_eq!(
        std::fs::read(&written).unwrap(),
        std::fs::read(&expected).unwrap()
    );
}

/// ATT-1, ATT-2: `Ctrl+O` in the input box opens the picker; "This
/// computer" lists the start folder's files that match what is typed;
/// Enter attaches one; "Browse…" opens the file dialog.
#[tokio::test]
async fn the_picker_attaches_a_file_of_this_computer() {
    let root = tree();
    let (mut app, _rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.screen_text(120, 30);
    app.ui.focus = crate::ui::FocusPane::Input;
    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )))
    .await;
    app.settle_background().await;
    let rows = |app: &App| app.ui.attach.as_ref().expect("the picker").rows();
    use crate::app::attach_picker::PickRow;
    assert_eq!(
        rows(&app),
        [
            PickRow::Heading("This computer".into()),
            PickRow::Browse,
            PickRow::File("report.txt".into()),
            PickRow::Notice(crate::app::attach_picker::SIGN_IN_ADDS.into()),
        ]
    );
    write(&mut app, "rep").await;
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    assert!(app.ui.attach.is_none());
    assert!(app.input.attachments[0].path.ends_with("report.txt"));

    app.handle_term_event(Event::Key(KeyEvent::new(
        KeyCode::Char('o'),
        KeyModifiers::CONTROL,
    )))
    .await;
    app.settle_background().await;
    key(&mut app, KeyCode::Enter).await;
    app.settle_background().await;
    assert_eq!(
        dialog(&app).title,
        "Attach a file",
        "Browse… opens the dialog"
    );
}

/// ATT-1: `/attach` opens the picker as its key does.
#[tokio::test]
async fn slash_attach_opens_the_picker() {
    let (mut app, _rx) = App::for_testing();
    app.screen_text(120, 30);
    app.ui.focus = crate::ui::FocusPane::Input;
    write(&mut app, "/attach").await;
    assert!(app.ui.completion.is_some(), "the command menu offers it");
    key(&mut app, KeyCode::Enter).await;
    assert!(app.ui.attach.is_some(), "Enter runs it: the picker is open");
}

/// ATT-1: `@` at the start of a word opens the picker; what follows filters
/// it; the choice's name takes the `@`'s place in the sentence and the file
/// is attached; Esc leaves what was typed.
#[tokio::test]
async fn at_opens_the_picker_and_names_the_choice_in_the_sentence() {
    let root = tree();
    let (mut app, _rx) = App::for_testing();
    app.workdir = root.path().to_path_buf();
    app.screen_text(120, 30);
    app.ui.focus = crate::ui::FocusPane::Input;
    write(&mut app, "see @").await;
    app.settle_background().await;
    assert!(app.ui.attach.is_some(), "the picker is open");
    write(&mut app, "rep").await;
    key(&mut app, KeyCode::Down).await;
    key(&mut app, KeyCode::Enter).await;
    assert_eq!(app.input.buffer, "see report.txt ");
    assert!(app.input.attachments[0].path.ends_with("report.txt"));

    write(&mut app, "and @").await;
    write(&mut app, "zz").await;
    key(&mut app, KeyCode::Esc).await;
    assert_eq!(
        app.input.buffer, "see report.txt and @zz",
        "Esc keeps the typing"
    );
    write(&mut app, " mail@host").await;
    assert!(app.ui.attach.is_none(), "an @ inside a word is a character");
}
