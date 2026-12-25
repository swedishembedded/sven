// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Help overlay - two-column grid of key bindings, shown on F1.

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Widget},
};

use super::centered_popup;
use crate::theme::{border_type, BAR_AGENT, BAR_TOOL, BG_ELEVATED, BORDER_FOCUS, TEXT, TEXT_DIM};
use crate::width_utils::{display_width, fit_to_width, truncate_to_width_exact};

/// The keys of the pane in focus and the global ones, from the key map;
/// every key is in the key reference.
pub struct HelpOverlay<'a> {
    pub ascii: bool,
    pub keymap: &'a crate::keymap::Keymap,
    /// The scope of the pane in focus.
    pub scope: crate::keymap::Scope,
}

impl Widget for HelpOverlay<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let width = 80u16.min(area.width.saturating_sub(4));
        let height = 34u16.min(area.height.saturating_sub(2));
        let popup_area = centered_popup(area, width, height);

        Clear.render(popup_area, buf);

        let bt = border_type(self.ascii);
        let block = Block::default()
            .title(Span::styled(
                "  Keys here  (any key closes; every key: docs/reference/keys.md)  ",
                Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD),
            ))
            .borders(Borders::ALL)
            .border_type(bt)
            .border_style(Style::default().fg(BORDER_FOCUS))
            .style(Style::default().bg(BG_ELEVATED));

        let inner = block.inner(popup_area);
        block.render(popup_area, buf);

        if inner.width < 20 || inner.height < 4 {
            return;
        }

        let mut owned: Vec<(String, String, bool)> = Vec::new();
        for scope in [self.scope, crate::keymap::Scope::Global] {
            owned.push((format!("── {} ──", scope.name()), String::new(), true));
            owned.extend(
                self.keymap
                    .in_scope(scope)
                    .into_iter()
                    .map(|(k, h)| (k, h, false)),
            );
        }
        let entries: Vec<(&str, &str, bool)> = owned
            .iter()
            .map(|(k, h, head)| (k.as_str(), h.as_str(), *head))
            .collect();
        // Split entries into two columns.
        let half = entries.len().div_ceil(2);
        let (left_entries, right_entries) = entries.split_at(half.min(entries.len()));

        let [left_col, right_col] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(inner)[..]
        else {
            return;
        };

        render_column(left_entries, left_col, buf);
        render_column(right_entries, right_col, buf);
    }
}

fn render_column(entries: &[(&str, &str, bool)], area: Rect, buf: &mut Buffer) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let key_width = 18usize;
    let lines: Vec<Line<'static>> = entries
        .iter()
        .take(area.height as usize)
        .map(|(key, desc, is_header)| {
            if *is_header {
                Line::from(vec![Span::styled(
                    key.to_string(),
                    Style::default().fg(TEXT_DIM).add_modifier(Modifier::ITALIC),
                )])
            } else {
                let key_str = truncate_to_width_exact(key, key_width);
                // Pad the key column to a consistent display width.
                let key_padded = format!(" {} ", fit_to_width(&key_str, key_width));
                let desc_avail = (area.width as usize).saturating_sub(display_width(&key_padded));
                let desc_str = truncate_to_width_exact(desc, desc_avail);
                Line::from(vec![
                    Span::styled(
                        key_padded,
                        Style::default().fg(BAR_TOOL).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(desc_str, Style::default().fg(TEXT)),
                ])
            }
        })
        .collect();

    Paragraph::new(lines)
        .style(Style::default().bg(BG_ELEVATED))
        .render(area, buf);
}
