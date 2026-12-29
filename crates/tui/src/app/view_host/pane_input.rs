// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works in any pane, for its clients. If your team needs expertise in
// extensible terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Keys and the pointer in the panes: routing a key to the view in focus, clicks,
//! drags, wheel and the text selection they make.

use ratatui::layout::Rect;

use super::*;

impl App {
    /// A key in the pane in focus that is not the chat's: the key map in the
    /// view's scopes (KEYW-3), then the view, then the application for an
    /// action the view does not take (ARC-3). Whether to quit.
    pub(crate) fn pane_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let id = self.focused_pane();
        let scopes = if self.ui.resizing {
            vec![crate::keymap::Scope::Resize]
        } else {
            let mut scopes = self.with_pane(id, |v, cx| v.scopes(cx)).unwrap_or_default();
            // A selection made by keys takes its keys first (VIS-1).
            if self.ui.selection.is_some_and(|s| s.pane == id && s.by_keys) {
                scopes.insert(0, crate::keymap::Scope::Select);
            }
            scopes
        };
        let Some(action) = self.keymap.press_in(
            &scopes,
            &mut self.ui.pending_keys,
            crate::keymap::Chord::of(k),
        ) else {
            return false;
        };
        if self.window_command(&action) {
            return false;
        }
        if self.select_key(id, &action) {
            return false;
        }
        match self.with_pane(id, |v, cx| v.act(&action, cx)) {
            Some(Reply::Took(effects)) => self.apply_effects(id, effects),
            _ => self.dispatch(action),
        }
    }

    /// A mouse event over the panes: a press puts focus on the pane under
    /// the pointer (MOU-1); the wheel scrolls the pane under the pointer and
    /// moves no focus (MOU-4). A pane that is not the chat gets the event;
    /// `None` leaves an event over the chat to the chat's own handling.
    pub(crate) fn pane_mouse(&mut self, mouse: &crossterm::event::MouseEvent) -> Option<bool> {
        use crossterm::event::{MouseButton, MouseEventKind};
        let area = self.ui.tab_area;
        // A border taken by a press follows the pointer until the release
        // (MOU-2, MOU-3); a press on a border or a title rule takes it.
        let taken = match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => self.border_drag_to(mouse.column, mouse.row),
            MouseEventKind::Up(MouseButton::Left) => self.border_release(),
            MouseEventKind::Down(MouseButton::Left) => self.border_press(mouse.column, mouse.row),
            _ => false,
        };
        if taken {
            return Some(false);
        }
        // A drag that began in a pane keeps selecting there wherever the
        // pointer goes (SLC-1), and its release copies (SLC-3).
        if let Some(selection) = self.ui.selection.filter(|s| s.dragging) {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.extend_selection(selection, mouse.column, mouse.row);
                    return Some(false);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    // A press and a release at one place in the chat is a
                    // click: the chat takes it on (SLC-3).
                    let click = selection.is_empty()
                        && Some(selection.pane) == self.chat_pane()
                        && mouse.modifiers.is_empty();
                    let quit = self.finish_selection();
                    return if click { None } else { Some(quit) };
                }
                _ => {}
            }
        }
        let (id, rect) = self
            .tab
            .arrange(area)
            .panes
            .into_iter()
            .find(|(_, r, _)| r.contains(ratatui::layout::Position::new(mouse.column, mouse.row)))
            .map(|(id, r, _)| (id, r))?;
        let wheel = matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        );
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.tab.set_focus(id);
            self.ui.selection = None;
        }
        // The wheel over a second chat pane of the conversation in use
        // scrolls that pane alone (WIN-6).
        let copy = self.tab.pane(id).is_some_and(|p| {
            p.view.name() == "chat"
                && p.view
                    .conversation()
                    .is_none_or(|c| *c == self.sessions.active_id)
        });
        if wheel && copy && self.chat_in_use() != Some(id) {
            self.scroll_chat_copy(
                id,
                if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                },
            );
            return Some(false);
        }
        let content = Rect {
            y: rect.y + 1,
            height: rect.height.saturating_sub(1),
            ..rect
        };
        if Some(id) == self.chat_pane() {
            // The chat's own clicks follow a press that began a selection;
            // a double or triple click only selects (SLC-3). A press with a
            // modifier is the terminal's, to open a link (MOU-5).
            if mouse.modifiers.is_empty() {
                self.undo_click_toggle(id, mouse);
                let press = self.begin_selection(id, content, mouse);
                if press.is_some_and(|p| p.count > 1) {
                    return Some(false);
                }
            }
            return None;
        }
        if !wheel && id != self.focused_pane() {
            return Some(false);
        }
        self.begin_selection(id, content, mouse);
        match self.with_pane(id, |v, cx| v.mouse(mouse, content, cx)) {
            Some(Reply::Took(effects)) => Some(self.apply_effects(id, effects)),
            _ => Some(false),
        }
    }

    /// A press of the left button in a text area of pane `id` begins a
    /// selection there (SLC-1); a double click selects the word, a triple
    /// click the line, each copied on release (SLC-3). The press, when it
    /// was in a text area.
    fn begin_selection(
        &mut self,
        id: PaneId,
        content: Rect,
        mouse: &crossterm::event::MouseEvent,
    ) -> Option<crate::windows::selection::Press> {
        use crate::windows::selection::{whole_line, word, Press, Selection};
        use crossterm::event::{MouseButton, MouseEventKind};
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return None;
        }
        let areas = self.pane_text_areas(id, content);
        let (index, text) = areas
            .iter()
            .enumerate()
            .find(|(_, a)| a.contains(mouse.column, mouse.row))?;
        let at = text.at(mouse.column, mouse.row);
        let press = Press::after(
            self.ui.last_press,
            tokio::time::Instant::now(),
            id,
            index,
            at,
        );
        self.ui.last_press = Some(press);
        let (anchor, end) = match press.count {
            2 => word(&text.lines, at),
            3 => whole_line(&text.lines, at),
            _ => (at, at),
        };
        self.ui.selection = Some(Selection {
            pane: id,
            area: index,
            anchor,
            end,
            dragging: true,
            words: None,
            by_keys: false,
            inclusive: false,
            lines: false,
        });
        Some(press)
    }

    /// A press soon after a click that expanded or collapsed a chat entry
    /// is the second of a double click: the entry goes back, so the text
    /// stays where the first press found it (SLC-3).
    fn undo_click_toggle(&mut self, id: PaneId, mouse: &crossterm::event::MouseEvent) {
        use crossterm::event::{MouseButton, MouseEventKind};
        let Some(item) = self.ui.last_click_toggle.take() else {
            return;
        };
        let soon = self.ui.last_press.is_some_and(|p| {
            p.pane == id
                && tokio::time::Instant::now().saturating_duration_since(p.when)
                    <= crate::windows::selection::MULTI_CLICK
        });
        if soon && matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.chat.focus = Some(item);
            self.toggle_chat_item();
        }
    }

    /// The text areas of pane `id` drawn into `content`. A chat pane that
    /// is not the one holding the conversation's cursor has none: it shows
    /// the end of the transcript or another conversation (WIN-6).
    pub(crate) fn pane_text_areas(
        &mut self,
        id: PaneId,
        content: Rect,
    ) -> Vec<crate::windows::selection::TextArea> {
        if self.is_chat(id) && self.chat_in_use() != Some(id) {
            return Vec::new();
        }
        self.with_pane(id, |v, cx| v.text_areas(content, cx))
            .unwrap_or_default()
    }

    /// Scrolls text area `index` of pane `id` by `lines`, down when
    /// positive (SLC-2, VIS-2). The chat's scroll is the application's.
    pub(crate) fn scroll_text_in(&mut self, id: PaneId, index: usize, lines: i32) {
        if self.is_chat(id) {
            if self.chat_in_use() == Some(id) {
                self.scroll_chat_text(index, lines);
            }
        } else {
            self.with_pane(id, |v, _| v.scroll_text(index, lines));
        }
    }

    /// The pane drawn under the cell (`x`, `y`), title row included.
    pub(crate) fn pane_at(&self, x: u16, y: u16) -> Option<PaneId> {
        self.tab
            .arrange(self.ui.tab_area)
            .panes
            .into_iter()
            .find(|(_, r, _)| r.contains(ratatui::layout::Position::new(x, y)))
            .map(|(id, _, _)| id)
    }

    /// The content rectangle of pane `id`, below its title row.
    pub(crate) fn pane_content(&self, id: PaneId) -> Option<Rect> {
        self.tab
            .arrange(self.ui.tab_area)
            .panes
            .into_iter()
            .find(|(p, _, _)| *p == id)
            .map(|(_, r, _)| Rect {
                y: r.y + 1,
                height: r.height.saturating_sub(1),
                ..r
            })
    }

    /// The text areas of pane `id` as it is drawn now.
    pub(crate) fn text_areas_of(&mut self, id: PaneId) -> Vec<crate::windows::selection::TextArea> {
        let Some(content) = self.pane_content(id) else {
            return Vec::new();
        };
        self.pane_text_areas(id, content)
    }

    /// Moves the selection's end to the pointer, held to its text area; a
    /// pointer beyond the area's top or bottom scrolls it on each tick, one
    /// line, or three more than two rows beyond (SLC-2).
    fn extend_selection(
        &mut self,
        mut selection: crate::windows::selection::Selection,
        x: u16,
        y: u16,
    ) {
        let areas = self.text_areas_of(selection.pane);
        let Some(area) = areas.get(selection.area) else {
            return;
        };
        selection.end = area.at(x, y);
        let (top, bottom) = (
            area.rect.y,
            area.rect.y + area.rect.height.saturating_sub(1),
        );
        self.ui.selection_edge = if y < top {
            Some(if top - y > 2 { -3 } else { -1 })
        } else if y > bottom {
            Some(if y - bottom > 2 { 3 } else { 1 })
        } else {
            None
        };
        self.ui.selection = Some(selection);
    }

    /// One tick of a selection held beyond its area's edge (SLC-2): the area
    /// scrolls and the selection's end follows to its edge line.
    pub(crate) fn selection_tick(&mut self) {
        let (Some(lines), Some(mut selection)) = (self.ui.selection_edge, self.ui.selection) else {
            return;
        };
        if !selection.dragging {
            self.ui.selection_edge = None;
            return;
        }
        self.scroll_text_in(selection.pane, selection.area, lines);
        let areas = self.text_areas_of(selection.pane);
        if let Some(area) = areas.get(selection.area) {
            let edge = if lines < 0 {
                area.rect.y
            } else {
                area.rect.y + area.rect.height.saturating_sub(1)
            };
            let x = if lines < 0 {
                area.rect.x
            } else {
                area.rect.x + area.rect.width
            };
            selection.end = area.at(x, edge);
            self.ui.selection = Some(selection);
        }
    }

    /// The release of a drag: the selection stays shown and its text is
    /// copied (SLC-3); a press and release at one place copies nothing.
    fn finish_selection(&mut self) -> bool {
        self.ui.selection_edge = None;
        let Some(mut selection) = self.ui.selection else {
            return false;
        };
        selection.dragging = false;
        if selection.is_empty() {
            self.ui.selection = None;
            return false;
        }
        let areas = self.text_areas_of(selection.pane);
        let Some(area) = areas.get(selection.area) else {
            self.ui.selection = None;
            return false;
        };
        let (start, end) = selection.span(area);
        let text = area.text(start, end);
        selection.words = Some(crate::windows::selection::digest(&text));
        self.ui.selection = Some(selection);
        if !text.is_empty() {
            self.copy_text(&text, "the selection");
        }
        false
    }
}
