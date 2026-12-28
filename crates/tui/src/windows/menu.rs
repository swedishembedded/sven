// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The menu (SL-SPEC-012 section 14.5): a float of entries for the thing
//! under the pointer or the view's cursor. An entry has words and either an
//! action of the key map, whose key it shows, or effects. It is a list: the
//! window system moves in it, chooses and closes it; the view only gives
//! the entries (`View::menu`).

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use super::view::Effect;
use crate::keys::Action;
use crate::width_utils::display_width;

/// What an entry does when chosen.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MenuDoes {
    /// An action of the key map, as its key does; the entry shows the key.
    Action(Action),
    /// Effects of the view (VIEW-4).
    Effects(Vec<Effect>),
}

/// One entry of a menu.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MenuEntry {
    pub words: String,
    pub does: MenuDoes,
}

impl MenuEntry {
    /// An entry that copies `text` and says it copied `what` (CPY-1).
    pub(crate) fn copy(words: impl Into<String>, text: String, what: &'static str) -> Self {
        Self {
            words: words.into(),
            does: MenuDoes::Effects(vec![Effect::Copy { text, what }]),
        }
    }

    /// An entry that raises `action`.
    pub(crate) fn action(words: impl Into<String>, action: Action) -> Self {
        Self {
            words: words.into(),
            does: MenuDoes::Action(action),
        }
    }
}

/// An open menu: its entries with their keys, the highlighted one, where it
/// is drawn and the pane it is of.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Menu {
    pub entries: Vec<(MenuEntry, Option<String>)>,
    pub selected: usize,
    pub pane: super::PaneId,
    /// The rectangle it is drawn in, inside the screen (MNU-1).
    pub rect: Rect,
}

impl Menu {
    /// A menu of `entries` (each with its key) for `pane`, next to `at` and
    /// inside `screen`.
    pub(crate) fn new(
        entries: Vec<(MenuEntry, Option<String>)>,
        pane: super::PaneId,
        at: Position,
        screen: Rect,
    ) -> Self {
        let inner = entries
            .iter()
            .map(|(e, key)| {
                display_width(&e.words) + key.as_ref().map_or(0, |k| display_width(k) + 2)
            })
            .max()
            .unwrap_or(0);
        let width = (u16::try_from(inner).unwrap_or(u16::MAX).saturating_add(4)).min(screen.width);
        let height = (u16::try_from(entries.len())
            .unwrap_or(u16::MAX)
            .saturating_add(2))
        .min(screen.height);
        let x = at.x.min(screen.right().saturating_sub(width)).max(screen.x);
        let y = (at.y + 1)
            .min(screen.bottom().saturating_sub(height))
            .max(screen.y);
        Self {
            entries,
            selected: 0,
            pane,
            rect: Rect::new(x, y, width, height),
        }
    }

    /// Moves the highlight one entry down, or up, around the end.
    pub(crate) fn step(&mut self, down: bool) {
        let n = self.entries.len().max(1);
        self.selected = if down {
            (self.selected + 1) % n
        } else {
            (self.selected + n - 1) % n
        };
    }

    /// The entry whose first letter is `c`, when no other's is (MNU-3).
    pub(crate) fn by_letter(&self, c: char) -> Option<usize> {
        let first = |e: &MenuEntry| e.words.chars().next().map(|f| f.to_ascii_lowercase());
        let c = c.to_ascii_lowercase();
        let mut found = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, (e, _))| first(e) == Some(c));
        match (found.next(), found.next()) {
            (Some((i, _)), None) => Some(i),
            _ => None,
        }
    }

    /// The entry under the cell (`x`, `y`), when it is on one.
    pub(crate) fn at(&self, x: u16, y: u16) -> Option<usize> {
        let inner = self.rect.inner(ratatui::layout::Margin::new(1, 1));
        inner
            .contains(Position::new(x, y))
            .then(|| usize::from(y - inner.y))
            .filter(|i| *i < self.entries.len())
    }

    /// Draws the menu over what is drawn, the highlighted entry reversed.
    pub(crate) fn draw(&self, buf: &mut Buffer, ascii: bool) {
        // A screen made smaller since it opened cuts it, never more.
        let rect = self.rect.intersection(buf.area);
        if rect.width < 3 || rect.height < 3 {
            return;
        }
        Clear.render(rect, buf);
        let block = Block::default().borders(Borders::ALL).border_set(if ascii {
            ratatui::symbols::border::Set {
                top_left: "+",
                top_right: "+",
                bottom_left: "+",
                bottom_right: "+",
                vertical_left: "|",
                vertical_right: "|",
                horizontal_top: "-",
                horizontal_bottom: "-",
            }
        } else {
            ratatui::symbols::border::PLAIN
        });
        let inner = block.inner(rect);
        block.render(rect, buf);
        for (i, (entry, key)) in self.entries.iter().enumerate() {
            let y = inner.y + u16::try_from(i).unwrap_or(u16::MAX);
            if y >= inner.bottom() {
                break;
            }
            let style = if i == self.selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            let row = Rect::new(inner.x, y, inner.width, 1);
            buf.set_style(row, style);
            buf.set_stringn(
                inner.x + 1,
                y,
                &entry.words,
                usize::from(inner.width),
                style,
            );
            if let Some(key) = key {
                let w = u16::try_from(display_width(key)).unwrap_or(0);
                let x = inner.right().saturating_sub(w + 1);
                buf.set_string(x, y, key, style.add_modifier(Modifier::DIM));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(words: &[&str]) -> Menu {
        Menu::new(
            words
                .iter()
                .map(|w| (MenuEntry::action(*w, Action::ModalCancel), None))
                .collect(),
            super::super::PaneId(0),
            Position::new(78, 22),
            Rect::new(0, 0, 80, 24),
        )
    }

    /// MNU-1, MNU-3: the menu is inside the screen; the highlight goes
    /// around the end; a first letter that is unique chooses, one that is
    /// not does nothing; a click maps to the entry under it.
    #[test]
    fn a_menu_stays_on_screen_and_is_a_list() {
        let mut m = menu(&["Copy path", "Copy diff", "Open in editor"]);
        assert!(
            m.rect.right() <= 80 && m.rect.bottom() <= 24,
            "{:?}",
            m.rect
        );
        m.step(false);
        assert_eq!(m.selected, 2, "around the start");
        m.step(true);
        assert_eq!(m.selected, 0);
        assert_eq!(m.by_letter('o'), Some(2));
        assert_eq!(m.by_letter('c'), None, "two begin with c");
        let first_row = m.rect.y + 1;
        assert_eq!(m.at(m.rect.x + 2, first_row + 1), Some(1));
        assert_eq!(m.at(0, 0), None);
    }
}
