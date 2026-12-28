// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Spec tests for named layouts in the application (SL-SPEC-012 LAY-3 to
//! LAY-7): `C-w Space` goes through the layouts, the palette lists each,
//! applying one keeps the views it names, "Save layout as" gives the tab's
//! tree in the form of the configuration, and a refused layout is said.
//!
//! Swedish Embedded AB implements terminal interfaces whose every view works
//! in any pane, for its clients. If your team needs expertise in extensible
//! terminal user interfaces then you can procure our services by sending an
//! email to info@swedishembedded.com.

use crate::app::App;
use crate::keys::Action;
use crate::ui::palette::PaletteRun;

fn names(app: &App) -> Vec<String> {
    app.tab
        .order()
        .into_iter()
        .filter_map(|id| app.tab.pane(id).map(|p| p.view.name().to_string()))
        .collect()
}

/// LAY-6, LAY-5: `C-w Space` applies the next layout, built-in first; the
/// chat pane stays the same pane through each.
#[tokio::test]
async fn the_next_layout_key_goes_through_the_layouts() {
    let (mut app, _rx) = App::for_testing();
    let chat = app.chat_pane();
    app.dispatch_action(Action::NextLayout).await;
    assert_eq!(names(&app), ["chat", "work"], "work");
    app.dispatch_action(Action::NextLayout).await;
    assert_eq!(names(&app), ["chat", "changes", "work"], "review");
    app.dispatch_action(Action::NextLayout).await;
    assert_eq!(names(&app), ["chat", "work", "attention"], "oversee");
    app.dispatch_action(Action::NextLayout).await;
    assert_eq!(names(&app), ["chat"], "around to chat");
    assert_eq!(app.chat_pane(), chat, "the same chat pane");
}

/// LAY-6: the palette lists every layout, and choosing one applies it.
#[tokio::test]
async fn the_palette_lists_every_layout() {
    let (mut app, _rx) = App::for_testing();
    let entries = app.palette_entries();
    for name in ["chat", "work", "review", "oversee"] {
        assert!(
            entries.iter().any(|e| e.label == format!("Layout: {name}")
                && e.run == PaletteRun::Layout(name.into())),
            "{name}"
        );
    }
    app.apply_layout("review").await;
    assert_eq!(names(&app), ["chat", "changes", "work"]);
}

/// LAY-7, D-33: "Save layout as" asks for a name, proposes one, and writes
/// the tab's tree under `tui.windows.layouts` of the user configuration
/// file as canonical block YAML, keeping the file's other keys; the layout
/// is a choice at once; a name that exists is confirmed before it is
/// replaced.
#[tokio::test]
async fn save_layout_writes_the_configuration_in_block_yaml() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let (mut app, _rx) = App::for_testing();
    let file = sven_config::scope::user_file().expect("a user configuration file");
    // The test writes only inside the temporary state root `for_testing`
    // set, never the person's own configuration.
    let root = sven_roots::state_root().expect("the tests' own state root");
    assert!(
        file.starts_with(root),
        "{} is outside {}",
        file.display(),
        root.display()
    );
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "tui:\n  theme: light\n").unwrap();
    app.apply_layout("review").await;

    app.dispatch_action(Action::SaveLayout).await;
    let prompt = app.ui.prompt.as_ref().expect("it asks for a name");
    assert_eq!(prompt.text, "layout-1", "a name is proposed");
    let key = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
    for _ in 0.."layout-1".len() {
        app.handle_term_event(key(KeyCode::Backspace)).await;
    }
    for c in "mine".chars() {
        app.handle_term_event(key(KeyCode::Char(c))).await;
    }
    app.handle_term_event(key(KeyCode::Enter)).await;
    assert!(app.ui.prompt.is_none());
    app.settle_layout_write().await;

    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("  theme: light"),
        "the other keys stay: {text}"
    );
    assert!(
        text.contains("  windows:\n    layouts:\n      mine:\n        row:\n          - view: chat\n            share: 2\n          - col:\n"),
        "block YAML:\n{text}\n{:?}",
        app.ui.toasts.iter().map(|t| t.message.clone()).collect::<Vec<_>>()
    );
    assert!(
        !text.contains('{') && !text.contains('['),
        "no flow form:\n{text}"
    );
    assert!(
        app.layout_choices().iter().any(|(n, _)| n == "mine"),
        "a choice at once"
    );

    // The same name again is confirmed before it is replaced.
    app.apply_layout("work").await;
    app.dispatch_action(Action::SaveLayout).await;
    let len = app.ui.prompt.as_ref().unwrap().text.len();
    for _ in 0..len {
        app.handle_term_event(key(KeyCode::Backspace)).await;
    }
    for c in "mine".chars() {
        app.handle_term_event(key(KeyCode::Char(c))).await;
    }
    app.handle_term_event(key(KeyCode::Enter)).await;
    assert!(
        app.ui
            .prompt
            .as_ref()
            .is_some_and(|p| p.label.contains("replace")),
        "asks before it replaces"
    );
    app.handle_term_event(key(KeyCode::Char('y'))).await;
    app.settle_layout_write().await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("      mine:\n        row:\n          - view: chat\n            share: 3\n"),
        "{text}"
    );
}

/// LAY-3: a configured layout that is refused is said at start, and the
/// others are still choices.
#[tokio::test]
async fn a_refused_layout_is_said() {
    let (mut app, _rx) = App::for_testing();
    app.tui_config
        .windows
        .layouts
        .insert("ghost".into(), serde_yaml::from_str("view: ghost").unwrap());
    app.say_refused_layouts();
    assert!(app.ui.toasts.iter().any(|t| t
        .message
        .contains("layout ghost: the root names no view `ghost`")));
    assert_eq!(app.layout_choices().len(), 4);
}
