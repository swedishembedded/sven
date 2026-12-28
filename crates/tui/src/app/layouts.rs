// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! Named layouts in the application (SL-SPEC-012 section 13.1): the
//! choices from the built-ins and the configuration, applying one to the
//! shown tab, the next one, and the tab's tree as configuration to save.

use sven_frontend::Layout;

use crate::app::App;
use crate::ui::toast::Toast;

/// What the person writes the saved layout under, to rename as they like.
const SAVED_NAME: &str = "my-layout";

impl App {
    /// Every layout the person can choose, built-in then configured
    /// (LAY-6); a refused configured layout is not one (LAY-3).
    pub(crate) fn layout_choices(&self) -> Vec<(String, Layout)> {
        crate::windows::layout::choices(&self.tui_config.windows.layouts, &self.views).0
    }

    /// Says, once each, which configured layouts were refused and why
    /// (LAY-3); sven goes on without them.
    pub(crate) fn say_refused_layouts(&mut self) {
        let (_, refused) =
            crate::windows::layout::choices(&self.tui_config.windows.layouts, &self.views);
        for message in refused {
            self.ui
                .push_toast(Toast::info(format!("{message}; it is not used")));
        }
    }

    /// Arranges the shown tab as the layout `name` (LAY-5); false when
    /// there is no such layout.
    pub(crate) async fn apply_layout(&mut self, name: &str) -> bool {
        let Some((_, layout)) = self.layout_choices().into_iter().find(|(n, _)| n == name) else {
            return false;
        };
        self.arrange_tab(&layout).await;
        self.last_layout = Some(name.to_string());
        true
    }

    /// Arranges the shown tab as `layout` (LAY-5) and asks each view it
    /// made what it loads.
    pub(crate) async fn arrange_tab(&mut self, layout: &Layout) {
        let before = self.tab.order();
        let views = &self.views;
        // A chat pane that closes stops nothing (WIN-7): its conversation
        // goes on and is in the library.
        drop(self.tab.apply(layout, &mut |view| views.make(view)));
        self.ui.selection = None;
        self.ui.resizing = false;
        for id in self.tab.order() {
            if !before.contains(&id) {
                let effects = self.with_pane(id, |v, cx| v.opened(cx)).unwrap_or_default();
                Box::pin(self.apply_effects(id, effects)).await;
            }
        }
    }

    /// Applies the layout after the one applied last, around the end
    /// (`C-w Space`, LAY-6).
    pub(crate) async fn next_layout(&mut self) {
        let choices = self.layout_choices();
        let at = self
            .last_layout
            .as_ref()
            .and_then(|last| choices.iter().position(|(n, _)| n == last))
            .map_or(1, |i| (i + 1) % choices.len());
        if let Some((name, _)) = choices.get(at) {
            let name = name.clone();
            self.apply_layout(&name).await;
        }
    }

    /// Shows the shown tab's tree in the form of the configuration, to
    /// paste under `tui.windows.layouts` (LAY-7). sven does not write the
    /// person's configuration file: a write would lose its comments.
    pub(crate) fn save_layout(&mut self) {
        let tree = serde_yaml::to_string(&self.tab.layout()).unwrap_or_default();
        let mut text = vec![
            format!(
                "The layout of this tab. Paste it into your configuration file and give it a name in place of `{SAVED_NAME}`; it is then a choice of C-w Space and the palette."
            ),
            String::new(),
            "tui:".into(),
            "  windows:".into(),
            "    layouts:".into(),
            format!("      {SAVED_NAME}:"),
        ];
        text.extend(tree.lines().map(|l| format!("        {l}")));
        let pager = crate::pager::PagerOverlay::with_title(
            text.into_iter().map(ratatui::text::Line::from).collect(),
            "Save layout",
        );
        self.open_with(crate::views::viewer::ViewerView::document(pager));
    }
}
