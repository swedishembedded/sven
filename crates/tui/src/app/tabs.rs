// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The application's tabs (SL-SPEC-012 W3): the commands that make, move to
//! and close tabs, each tab's name and mark, and the tab line under the
//! status line. The shown tab is `App::tab`; the others wait in
//! `App::tabs`.

use ratatui::{buffer::Buffer, layout::Rect};

use crate::app::App;
use crate::keys::Action;
use crate::windows::chrome::TabEntry;
use crate::windows::tab::Tab;

impl App {
    /// The area of the tab's panes in a screen of `area`: below the status
    /// line, and below the tab line when there are two tabs or more
    /// (TAB-1).
    pub(crate) fn tab_area_of(&self, area: Rect) -> Rect {
        let top = area.height.min(1 + u16::from(self.tabs.len() > 1));
        Rect {
            y: area.y + top,
            height: area.height - top,
            ..area
        }
    }

    /// The row of the tab line in a screen of `area`, when it shows.
    fn tab_line_of(&self, area: Rect) -> Option<Rect> {
        (self.tabs.len() > 1 && area.height > 2).then(|| Rect {
            y: area.y + 1,
            height: 1,
            ..area
        })
    }

    /// Carries out a tab command; false when `action` is none.
    pub(crate) async fn tab_command(&mut self, action: &Action) -> bool {
        match action {
            Action::NewTab => {
                let name = self.focused_view_name();
                if let Some(view) = self.views.make(name) {
                    let tab = self.tabs.make(view);
                    self.show_new_tab(tab).await;
                }
            }
            Action::PaneToNewTab => {
                let id = self.focused_pane();
                match self.tab.close(id) {
                    Ok(view) => {
                        let tab = self.tabs.make(view);
                        self.show_made_tab(tab);
                    }
                    Err(_) => self.ui.push_toast(crate::ui::toast::Toast::info(
                        "the pane is alone in its tab already",
                    )),
                }
            }
            Action::NextTab | Action::PrevTab => {
                if self
                    .tabs
                    .cycle(matches!(action, Action::NextTab), &mut self.tab)
                {
                    self.tab_changed();
                }
            }
            Action::GoToTab(n) => self.show_tab(usize::from(n.saturating_sub(1))),
            _ => return false,
        }
        self.follow_chat_focus().await;
        true
    }

    /// Adds `tab` after the shown one and shows it.
    pub(crate) fn show_made_tab(&mut self, tab: Tab) {
        self.tabs.add(tab, &mut self.tab);
        self.tab_changed();
    }

    /// Adds `tab`, made of a new view, after the shown one, shows it and
    /// asks its view what it loads.
    async fn show_new_tab(&mut self, tab: Tab) {
        self.show_made_tab(tab);
        let id = self.focused_pane();
        let effects = self.with_pane(id, |v, cx| v.opened(cx)).unwrap_or_default();
        Box::pin(self.apply_effects(id, effects)).await;
    }

    /// Shows tab `index`, from 0, when there is one.
    pub(crate) fn show_tab(&mut self, index: usize) {
        if self.tabs.show(index, &mut self.tab) {
            self.tab_changed();
        }
    }

    /// Closes the shown tab, whose last pane closed, and shows the one shown
    /// before it; false for the last tab, which stays (WIN-7).
    pub(crate) fn close_shown_tab(&mut self) -> bool {
        if self.tabs.close_shown(&mut self.tab).is_none() {
            return false;
        }
        self.tab_changed();
        true
    }

    /// What is tied to the panes of the tab that showed goes with it: the
    /// selection and the resize mode.
    fn tab_changed(&mut self) {
        self.ui.selection = None;
        self.ui.selection_edge = None;
        self.ui.resizing = false;
    }

    /// Each tab's number, name and mark, in order (WIN-4, TAB-1, TAB-3).
    fn tab_entries(&mut self) -> Vec<TabEntry> {
        let shown = self.tabs.shown();
        (0..self.tabs.len())
            .map(|index| {
                let (name, waits) = if index == shown {
                    (self.tab_name(&self.tab), false)
                } else {
                    let tab = self.tabs.hidden(index).expect("a hidden tab");
                    (self.tab_name(tab), self.tab_waits(tab))
                };
                TabEntry {
                    number: index + 1,
                    name,
                    shown: index == shown,
                    waits,
                }
            })
            .collect()
    }

    /// A tab's name: the title of its chat's conversation, or the name of
    /// the view in focus when it has no chat (WIN-4).
    fn tab_name(&self, tab: &Tab) -> String {
        let has_chat = tab
            .order()
            .iter()
            .any(|id| tab.pane(*id).is_some_and(|p| p.view.name() == "chat"));
        if has_chat {
            if let Some(entry) = self.sessions.get(&self.sessions.active_id) {
                if !entry.title.is_empty() {
                    return entry.title.clone();
                }
            }
            return "chat".into();
        }
        tab.pane(tab.focus())
            .map_or("", |p| p.view.name())
            .to_string()
    }

    /// Whether a view of `tab` holds something that waits for the person.
    fn tab_waits(&self, tab: &Tab) -> bool {
        tab.order().iter().any(|id| {
            tab.pane(*id)
                .is_some_and(|p| self.with_context(|cx| p.view.waits(cx)))
        })
    }

    /// Draws the tab line under the status line, when it shows (TAB-1).
    pub(crate) fn draw_tab_line(&mut self, area: Rect, buf: &mut Buffer, ascii: bool) {
        let Some(line) = self.tab_line_of(area) else {
            return;
        };
        let entries = self.tab_entries();
        crate::windows::chrome::tab_line(buf, line, &entries, ascii);
    }

    /// A click on the tab line shows the tab under it (MOU-2); false when
    /// the click is not on a tab's name.
    pub(crate) fn tab_line_click(&mut self, column: u16, row: u16) -> bool {
        let screen = self.ui.screen_area;
        let Some(line) = self.tab_line_of(screen) else {
            return false;
        };
        if row != line.y {
            return false;
        }
        let entries = self.tab_entries();
        match crate::windows::chrome::tab_at(line, &entries, column) {
            Some(index) => {
                self.show_tab(index);
                true
            }
            None => false,
        }
    }
}
