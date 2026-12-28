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
