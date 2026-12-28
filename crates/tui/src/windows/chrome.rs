// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The chrome (SL-SPEC-012 section 9.1): one title row on top of each pane
//! and one dim column between panes side by side, drawn by one function for
//! every pane (CHR-7). A view cannot change it.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Span,
    widgets::{Block, BorderType, Borders, Widget},
};

use crate::theme::{BORDER_DIM, BORDER_FOCUS, BORDER_RESIZE, TEXT_DIM};

use super::view::Title;

/// How a title row is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
    /// The tab's one pane: the rule the chat always had, lit when its view
    /// says so.
    Alone,
    /// The pane in focus among others: a heavy rule, a bold title, the focus
    /// colour (CHR-4).
    Focus,
    /// Another pane: a light, dim rule.
    Other,
    /// The pane in the resize mode: the resize colour (WIN-9a).
    Resize,
}

impl Emphasis {
    pub(crate) fn of(focused: bool, many: bool, resizing: bool) -> Self {
        match (resizing, many, focused) {
            (true, _, _) => Self::Resize,
            (false, false, _) => Self::Alone,
            (false, true, true) => Self::Focus,
            (false, true, false) => Self::Other,
        }
    }
}

/// The words of a title: the view's name, then its state after a dot
/// (CHR-2).
pub(crate) fn words(title: &Title) -> String {
    if title.state.is_empty() {
        title.name.clone()
    } else {
        format!("{} · {}", title.name, title.state)
    }
}

/// Draws the title row of a pane into `row`.
pub(crate) fn title_row(
    buf: &mut Buffer,
    row: Rect,
    title: &Title,
    emphasis: Emphasis,
    ascii: bool,
) {
    let lit = match emphasis {
        Emphasis::Alone => title.lit,
        Emphasis::Focus | Emphasis::Resize => true,
        Emphasis::Other => false,
    };
    let colour = match emphasis {
        Emphasis::Resize => BORDER_RESIZE,
        _ if lit => BORDER_FOCUS,
        _ => BORDER_DIM,
    };
    let border_type = match (emphasis, ascii) {
        (Emphasis::Focus | Emphasis::Resize, false) => BorderType::Thick,
        _ => BorderType::Plain,
    };
    let title_style = if lit {
        Style::default().add_modifier(Modifier::BOLD).fg(colour)
    } else {
        Style::default().fg(TEXT_DIM)
    };
    let mut block = Block::default()
        .title(Span::styled(format!(" {} ", words(title)), title_style))
        .borders(Borders::TOP)
        .border_type(border_type)
        .border_style(Style::default().fg(colour));
    if ascii {
        // `=` marks the pane in focus and `-` the others (CHR-4).
        let line = if matches!(emphasis, Emphasis::Focus | Emphasis::Resize) {
            "="
        } else {
            "-"
        };
        block = block.border_set(ratatui::symbols::border::Set {
            horizontal_top: line,
            ..ratatui::symbols::border::PLAIN
        });
    }
    block.render(row, buf);
}

/// A tab as the tab line shows it (TAB-1, TAB-3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabEntry {
    /// Its number, from 1: the key `C-w` and the number shows it.
    pub number: usize,
    pub name: String,
    pub shown: bool,
    /// It does not show and something in it waits for the person.
    pub waits: bool,
}

/// The longest name of a tab in the tab line, in columns.
const TAB_NAME_MAX: usize = 24;

/// Each tab's words on the tab line in `line` and the columns they take,
/// as far as they fit: `[2 review]` for the shown tab, `3 build!` for a
/// hidden one that waits.
fn tab_words(line: Rect, entries: &[TabEntry], ascii: bool) -> Vec<(u16, String, usize)> {
    let mut out = Vec::new();
    let mut x = line.x + 1;
    for (index, e) in entries.iter().enumerate() {
        let name = crate::width_utils::cut_end(&e.name, TAB_NAME_MAX, ascii);
        let words = if e.shown {
            format!("[{} {name}]", e.number)
        } else {
            format!("{} {name}{}", e.number, if e.waits { "!" } else { "" })
        };
        let width = crate::width_utils::display_width(&words) as u16;
        if x + width > line.right() {
            break;
        }
        out.push((x, words, index));
        x += width + 2;
    }
    out
}

/// Draws the tab line: one row of the tabs' numbers and names, the shown
/// one bold in brackets (TAB-1), a hidden one that waits marked `!`
/// (TAB-3).
pub(crate) fn tab_line(buf: &mut Buffer, line: Rect, entries: &[TabEntry], ascii: bool) {
    ratatui::widgets::Clear.render(line, buf);
    for (x, words, index) in tab_words(line, entries, ascii) {
        let style = if entries[index].shown {
            Style::default()
                .fg(BORDER_FOCUS)
                .add_modifier(Modifier::BOLD)
        } else if entries[index].waits {
            Style::default().fg(crate::theme::SE_YELLOW)
        } else {
            Style::default().fg(TEXT_DIM)
        };
        buf.set_string(x, line.y, words, style);
    }
}

/// The index of the tab whose words are at `column` of the tab line.
pub(crate) fn tab_at(line: Rect, entries: &[TabEntry], column: u16) -> Option<usize> {
    tab_words(line, entries, false)
        .into_iter()
        .find(|(x, words, _)| {
            column >= *x && column < x + crate::width_utils::display_width(words) as u16
        })
        .map(|(_, _, index)| index)
}

/// Draws one separator column between panes side by side (CHR-5).
pub(crate) fn separator(buf: &mut Buffer, column: Rect, ascii: bool) {
    let symbol = if ascii { "|" } else { "│" };
    for y in column.y..column.y + column.height {
        for x in column.x..column.x + column.width {
            buf[(x, y)]
                .set_symbol(symbol)
                .set_style(Style::default().fg(BORDER_DIM));
        }
    }
}

/// Draws a view's placeholder at the top left of `area`, one column in, as
/// two short lines cut by words (PH-1 to PH-3). The key of its action is
/// read from the key map in force; an action with no key is named with the
/// palette's own key.
pub(crate) fn placeholder(
    buf: &mut Buffer,
    area: Rect,
    placeholder: &super::view::Placeholder,
    keymap: &crate::keymap::Keymap,
) {
    use crate::keymap::Scope;
    use crate::keys::Action;
    use ratatui::text::Line;
    use ratatui::widgets::{Paragraph, Wrap};
    let mut lines = vec![Line::from(Span::styled(
        placeholder.what.clone(),
        Style::default().fg(crate::theme::TEXT),
    ))];
    use super::view::Next;
    let next = match &placeholder.next {
        Some(Next::Do {
            words,
            action,
            scope,
        }) => Some(
            match keymap
                .keys_for(*scope, action)
                .or_else(|| keymap.keys_for(Scope::Global, action))
            {
                Some(key) => format!("{words}: {key}."),
                None => {
                    let palette = keymap
                        .keys_for(Scope::Global, &Action::OpenPalette)
                        .unwrap_or_default();
                    format!("{words}: from the palette ({palette}).")
                }
            },
        ),
        Some(Next::Say(words)) => Some(words.clone()),
        None => None,
    };
    if let Some(next) = next {
        lines.push(Line::from(Span::styled(
            next,
            Style::default().fg(TEXT_DIM),
        )));
    }
    let inner = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(2),
        ..area
    };
    Paragraph::new(lines)
        .wrap(Wrap { trim: true })
        .render(inner, buf);
}
