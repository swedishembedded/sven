// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The command palette drawn over the frame: the filter on top, then the
//! entries the filter keeps with their keys, command or reason, the selected
//! one marked. An entry that cannot run now is dimmed.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Widget},
};

use crate::keys::Action;
use crate::theme::{BAR_AGENT, TEXT, TEXT_DIM};
use crate::width_utils::{display_width, truncate_to_width_exact};

/// What an entry does when run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PaletteRun {
    /// Raise a key map action.
    Action(Action),
    /// Put a slash command in the input box, to complete or send.
    Command(String),
    /// Arrange the tab as the named layout (SL-SPEC-012 LAY-6).
    Layout(String),
    /// Nothing: the entry says why it is not available.
    Unavailable,
}

/// One entry of the palette.
#[derive(Debug, Clone)]
pub(crate) struct PaletteEntry {
    pub label: String,
    /// The keys that raise it, or the command, or the reason it is not
    /// available.
    pub detail: String,
    pub run: PaletteRun,
}

pub(crate) struct PaletteOverlay<'a> {
    pub filter: &'a str,
    pub entries: &'a [PaletteEntry],
    pub selected: usize,
    pub ascii: bool,
}

impl Widget for PaletteOverlay<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let width = area.width.saturating_sub(4).min(72);
        let height = area.height.saturating_sub(2).min(18);
        if width < 20 || height < 4 {
            return;
        }
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 3,
            width,
            height,
        );
        Clear.render(popup, buf);
        let mut block = Block::default()
            .borders(Borders::ALL)
            .title(" Commands ")
            .border_style(Style::default().fg(TEXT_DIM));
        if self.ascii {
            block = block.border_set(ratatui::symbols::border::PLAIN);
        }
        let inner = block.inner(popup);
        block.render(popup, buf);

        let mut lines = vec![Line::from(vec![
            Span::styled("> ", Style::default().fg(BAR_AGENT)),
            Span::styled(self.filter.to_string(), Style::default().fg(TEXT)),
        ])];
        let rows = inner.height.saturating_sub(1) as usize;
        if self.entries.is_empty() {
            lines.push(Line::styled(
                "  nothing matches",
                Style::default().fg(TEXT_DIM),
            ));
        }
        // Keep the selected entry in view.
        let first = self.selected.saturating_sub(rows.saturating_sub(1));
        let cols = inner.width as usize;
        for (i, entry) in self.entries.iter().enumerate().skip(first).take(rows) {
            let detail_w = display_width(&entry.detail).min(cols / 2);
            let label_w = cols.saturating_sub(detail_w + 3);
            let label = truncate_to_width_exact(&entry.label, label_w);
            let pad = label_w.saturating_sub(display_width(&label));
            let detail = truncate_to_width_exact(&entry.detail, detail_w);
            let mut style = if entry.run == PaletteRun::Unavailable {
                Style::default().fg(TEXT_DIM)
            } else {
                Style::default().fg(TEXT)
            };
            let marker = if i == self.selected {
                style = style.fg(BAR_AGENT).add_modifier(Modifier::BOLD);
                if self.ascii {
                    "> "
                } else {
                    "\u{25b6} "
                }
            } else {
                "  "
            };
            lines.push(Line::from(vec![
                Span::styled(marker, style),
                Span::styled(format!("{label}{} ", " ".repeat(pad)), style),
                Span::styled(detail, Style::default().fg(TEXT_DIM)),
            ]));
        }
        Paragraph::new(lines).render(inner, buf);
    }
}
