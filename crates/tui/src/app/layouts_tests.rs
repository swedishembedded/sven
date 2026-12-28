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

/// LAY-7: "Save layout as" shows the tab's tree as the configuration takes
/// it, to paste under `tui.windows.layouts`.
#[tokio::test]
async fn save_layout_shows_the_tab_s_tree_as_configuration() {
    let (mut app, _rx) = App::for_testing();
    app.apply_layout("review").await;
    let expected = serde_yaml::to_string(&app.tab.layout()).unwrap();
    app.dispatch_action(Action::SaveLayout).await;
    let shown = app
        .view_named("viewer")
        .expect("the viewer shows it")
        .probe()
        .join("\n");
    assert!(
        shown.contains("tui:\n  windows:\n    layouts:\n      my-layout:"),
        "{shown}"
    );
    for line in expected.lines() {
        assert!(shown.contains(line), "{line} in\n{shown}");
    }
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
