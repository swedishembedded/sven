// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The menu in the application (SL-SPEC-012 section 14.5): a right click in
//! a pane, or `OpenMenu`, asks the pane's view for the menu of what is at
//! that point or under its cursor and opens it as a float next to it. While
//! it is open it takes every key and click: it moves, chooses by `Enter`, by
//! a click or by a first letter no other entry has, and closes by `Esc` or
//! a click outside. A selection shown in the pane adds its own entries.

use crossterm::event::{KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use crate::app::App;
use crate::keymap::Scope;
use crate::keys::Action;
use crate::windows::menu::{Menu, MenuDoes, MenuEntry};
use crate::windows::PaneId;

impl App {
    /// Opens the menu of pane `id` for what is at `at`, or under its cursor
    /// when `at` is none (MNU-1, MNU-2). A pane with no menu there opens
    /// none.
    pub(crate) fn open_menu(&mut self, id: PaneId, at: Option<Position>) {
        let mut entries = self.selection_menu(id);
        let scope = if Some(id) == self.chat_pane() {
            entries.extend(self.chat_menu());
            Scope::Chat
        } else {
            let content = self.pane_content(id).unwrap_or_default();
            entries.extend(
                self.with_pane(id, |v, cx| v.menu(at, content, cx))
                    .unwrap_or_default(),
            );
            self.tab.pane(id).map_or(Scope::Global, |p| p.view.scope())
        };
        if entries.is_empty() {
            return;
        }
        let keyed = entries
            .into_iter()
            .map(|e| {
                let key = match &e.does {
                    MenuDoes::Action(action) => self
                        .keymap
                        .keys_for(scope, action)
                        .or_else(|| self.keymap.keys_for(Scope::Global, action)),
                    MenuDoes::Effects(_) => None,
                };
                (e, key)
            })
            .collect();
        let at = at.or_else(|| self.menu_anchor(id)).unwrap_or_default();
        self.ui.menu = Some(Menu::new(keyed, id, at, self.ui.screen_area));
    }

    /// Where a menu opened by its key is drawn: by the chat's highlighted
    /// entry, or at the top of the pane.
    fn menu_anchor(&self, id: PaneId) -> Option<Position> {
        if Some(id) == self.chat_pane() {
            if let Some((x, y)) = self.highlighted_item_cell() {
                return Some(Position::new(x, y));
            }
        }
        self.pane_content(id).map(|r| Position::new(r.x + 2, r.y))
    }

    /// The entries of a selection shown in pane `id`: the selected text, and
    /// as a markdown quote (MNU-4).
    fn selection_menu(&mut self, id: PaneId) -> Vec<MenuEntry> {
        let text = if Some(id) == self.chat_pane() {
            self.chat_selection_text()
        } else {
            self.ui.selection.filter(|s| s.pane == id).and_then(|s| {
                let areas = self.text_areas_of(id);
                let area = areas.get(s.area)?;
                let (start, end) = s.span(area);
                Some(crate::windows::selection::text(&area.lines, start, end))
            })
        };
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            return Vec::new();
        };
        let quoted = text
            .lines()
            .map(|l| format!("> {l}"))
            .collect::<Vec<_>>()
            .join("\n");
        vec![
            MenuEntry::copy("Copy", text, "the selection"),
            MenuEntry::copy("Copy as markdown quote", quoted, "the selection as a quote"),
        ]
    }

    /// A key while the menu is open: it moves, chooses or closes (MNU-3).
    pub(crate) async fn handle_menu_key(&mut self, k: &KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::Menu) else {
            return false;
        };
        let Some(menu) = self.ui.menu.as_mut() else {
            return false;
        };
        let chosen = match action {
            Action::ModalCancel => {
                self.ui.menu = None;
                None
            }
            Action::ModalUp | Action::ModalDown => {
                menu.step(action == Action::ModalDown);
                None
            }
            Action::ModalConfirm => Some(menu.selected),
            Action::InputChar(c) => menu.by_letter(c),
            _ => None,
        };
        match chosen {
            Some(index) => self.choose_menu_entry(index).await,
            None => false,
        }
    }

    /// A click while the menu is open: on an entry it chooses it, anywhere
    /// else it closes the menu. Every other event of the mouse waits.
    pub(crate) async fn menu_mouse(&mut self, mouse: &MouseEvent) -> bool {
        let Some(menu) = self.ui.menu.as_ref() else {
            return false;
        };
        if !matches!(
            mouse.kind,
            MouseEventKind::Down(MouseButton::Left | MouseButton::Right)
        ) {
            return false;
        }
        match menu.at(mouse.column, mouse.row) {
            Some(index) => self.choose_menu_entry(index).await,
            None => {
                self.ui.menu = None;
                false
            }
        }
    }

    /// Closes the menu and carries out its entry `index`, in its pane;
    /// whether to quit.
    async fn choose_menu_entry(&mut self, index: usize) -> bool {
        let Some(menu) = self.ui.menu.take() else {
            return false;
        };
        let Some((entry, _)) = menu.entries.into_iter().nth(index) else {
            return false;
        };
        match entry.does {
            MenuDoes::Action(action) => {
                self.tab.set_focus(menu.pane);
                self.dispatch(action).await
            }
            MenuDoes::Effects(effects) => self.apply_effects(menu.pane, effects).await,
        }
    }

    /// Draws the open menu over everything else (FLT-1).
    pub(crate) fn draw_menu(&self, buf: &mut ratatui::buffer::Buffer) {
        if let Some(menu) = &self.ui.menu {
            menu.draw(buf, self.ascii());
        }
    }
}
