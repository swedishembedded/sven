// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Chat pane widget - borderless (top+bottom HR only) scrollable markdown display.
//!
//! The pane uses only TOP and BOTTOM borders so that terminal text selection
//! does not capture `│` border characters, enabling clean copy-paste.

use std::collections::HashSet;

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Widget},
};

use crate::markdown::StyledLines;
use crate::pager::{highlight_match_in_line, tint_match_line};

use crate::theme::{open_pane_block, BG};
use crate::width_utils::truncate_to_width_exact;

// ── ChatPane widget ───────────────────────────────────────────────────────────

/// Scrollable chat pane with open (top+bottom only) borders.
/// Segment actions (yank, edit, rerun, delete) are keyboard-first: use y/e/r/x
/// when the chat pane is focused; the focused segment is determined by scroll position.
pub struct ChatPane<'a> {
    pub lines: &'a StyledLines,
    pub scroll_offset: usize,
    pub focused: bool,
    pub ascii: bool,
    pub search_query: &'a str,
    pub search_matches: &'a [usize],
    pub search_current: usize,
    pub search_regex: Option<&'a regex::Regex>,
    pub editing_line_range: Option<(usize, usize)>,
    /// Total number of conversation segments (for the title counter).
    pub segment_count: usize,
    /// True when the user has scrolled up and auto-scroll is paused.
    pub auto_scroll_paused: bool,
    /// Line range (start, end) of the keyboard-highlighted segment when chat has focus.
    /// Drawn as a subtle full-line highlight; actions (e/y/r/x) apply to this segment.
    pub highlight_line_range: Option<(usize, usize)>,
    /// Draw the top rule. In a pane the window system draws it as the
    /// pane's title row (SL-SPEC-012 CHR-1), and the pane leaves it out.
    pub top_rule: bool,
}

impl ChatPane<'_> {
    /// The rows of `area` that show the transcript's lines: inside the
    /// rules, and without the row of the paused banner.
    pub(crate) fn transcript_area(
        area: Rect,
        line_count: usize,
        scroll_offset: usize,
        auto_scroll_paused: bool,
    ) -> Rect {
        let inner = open_pane_block("", false, false).inner(area);
        let below_full_pane = line_count.saturating_sub(scroll_offset + usize::from(inner.height));
        let banner_reserved =
            u16::from(auto_scroll_paused && below_full_pane > 0 && inner.height > 2);
        Rect {
            height: inner.height - banner_reserved,
            ..inner
        }
    }
}

impl Widget for ChatPane<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let title = if self.segment_count > 0 {
            format!("Chat  [{} msgs]", self.segment_count)
        } else {
            "Chat".to_string()
        };

        let mut block = open_pane_block(&title, self.focused, self.ascii);
        if !self.top_rule {
            block = block.borders(ratatui::widgets::Borders::BOTTOM);
        }
        // The inner area is the same with the rule or without: a pane's
        // title row stands where the rule was.
        let inner = open_pane_block(&title, self.focused, self.ascii).inner(area);
        // Clear inner area before rendering to prevent stale cells from
        // persisting when content shrinks or the scroll offset changes.
        Clear.render(inner, buf);
        if self.top_rule {
            block.render(area, buf);
        } else {
            block.render(
                Rect {
                    y: area.y + 1,
                    height: area.height.saturating_sub(1),
                    ..area
                },
                buf,
            );
        }

        let match_set: HashSet<usize> = self.search_matches.iter().copied().collect();
        let current_match_line = self.search_matches.get(self.search_current).copied();

        // While paused with content below the view, the last row says how
        // much (and the content gives up that row for it).
        let below_full_pane = self
            .lines
            .len()
            .saturating_sub(self.scroll_offset + usize::from(inner.height));
        let content = Self::transcript_area(
            area,
            self.lines.len(),
            self.scroll_offset,
            self.auto_scroll_paused,
        );
        let banner_reserved = inner.height - content.height;
        let content_height = content.height;
        let content_width = inner.width;

        let visible: Vec<Line<'static>> = self
            .lines
            .iter()
            .enumerate()
            .skip(self.scroll_offset)
            .take(content_height as usize)
            .map(|(i, line)| {
                let is_current = !self.search_query.is_empty() && current_match_line == Some(i);
                let is_other =
                    !self.search_query.is_empty() && !is_current && match_set.contains(&i);
                if is_current {
                    highlight_match_in_line(line.clone(), self.search_query, self.search_regex)
                } else if is_other {
                    tint_match_line(line.clone())
                } else {
                    line.clone()
                }
            })
            .collect();

        // Content rect: only this region may be tinted (keeps highlights inside chat pane).
        let content_rect = Rect::new(inner.x, inner.y, content_width, content_height);

        Paragraph::new(visible)
            .style(Style::default().bg(BG))
            .render(content_rect, buf);

        // ── Segment highlight (j/k selection; clipped to content_rect) ───────
        if let Some((seg_start, seg_end)) = self.highlight_line_range {
            let highlight_style = Style::default().bg(Color::Rgb(35, 45, 55));
            for vis_row in 0..content_height as usize {
                let abs_line = vis_row + self.scroll_offset;
                if abs_line >= seg_start && abs_line < seg_end {
                    let y = inner.y + vis_row as u16;
                    let row_rect = Rect::new(inner.x, y, content_width, 1);
                    let clipped = content_rect.intersection(row_rect);
                    if !clipped.is_empty() {
                        buf.set_style(clipped, highlight_style);
                    }
                }
            }
        }

        // ── Edit highlight (clipped to content_rect) ─────────────────────────
        if let Some((seg_start, seg_end)) = self.editing_line_range {
            let edit_style = Style::default().bg(Color::Rgb(0, 45, 65));
            for vis_row in 0..content_height as usize {
                let abs_line = vis_row + self.scroll_offset;
                if abs_line >= seg_start && abs_line < seg_end {
                    let y = inner.y + vis_row as u16;
                    let row_rect = Rect::new(inner.x, y, content_width, 1);
                    let clipped = content_rect.intersection(row_rect);
                    if !clipped.is_empty() {
                        buf.set_style(clipped, edit_style);
                    }
                }
            }
        }

        // ── Auto-scroll paused banner ─────────────────────────────────────────
        // The only scroll-position affordance, by design - no scrollbar glyph:
        // a visible scrollbar would sit inside the pane's right edge, which
        // the pane keeps free of controls (see the module docs above).
        if self.auto_scroll_paused && banner_reserved > 0 {
            let banner_y = inner.y + content_height;
            let below = below_full_pane + 1; // the banner covers one more line
            let noun = if below == 1 { "line" } else { "lines" };
            let msg = if self.ascii {
                format!("v  {below} {noun} below -- G to follow  v")
            } else {
                format!("↓  {below} {noun} below  ·  G to follow  ↓")
            };
            let msg_chars = truncate_to_width_exact(&msg, inner.width as usize);
            // Fill the banner row with the highlighted background.
            for col in inner.x..inner.x + inner.width {
                buf[(col, banner_y)].set_bg(Color::Rgb(60, 45, 0));
            }
            Paragraph::new(Line::from(vec![Span::styled(
                msg_chars,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )]))
            .alignment(Alignment::Center)
            .render(Rect::new(inner.x, banner_y, inner.width, 1), buf);
        }
    }
}

// ── nvim_cursor_screen_pos ────────────────────────────────────────────────────

/// Compute the screen position of the Neovim cursor inside the chat pane.
pub fn nvim_cursor_screen_pos(
    inner: Rect,
    cursor: (u16, u16),
    scroll_offset: usize,
    focused: bool,
) -> Option<(u16, u16)> {
    if !focused {
        return None;
    }
    let (cursor_row, cursor_col) = cursor;
    let visible_row = usize::from(cursor_row).checked_sub(scroll_offset)?;
    if visible_row >= usize::from(inner.height) {
        return None;
    }
    Some((
        inner.x + cursor_col.min(inner.width.saturating_sub(1)),
        // In range: `visible_row < inner.height`, which is a u16.
        inner.y + visible_row as u16,
    ))
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(n: usize) -> StyledLines {
        (0..n).map(|i| Line::from(format!("line {i}"))).collect()
    }

    fn pane<'a>(styled_lines: &'a StyledLines, count: usize) -> ChatPane<'a> {
        ChatPane {
            top_rule: true,
            lines: styled_lines,
            scroll_offset: 0,
            focused: true,
            ascii: false,
            search_query: "",
            search_matches: &[],
            search_current: 0,
            search_regex: None,
            editing_line_range: None,
            segment_count: count,
            auto_scroll_paused: false,
            highlight_line_range: None,
        }
    }

    #[test]
    fn text_starts_at_column_zero_with_no_left_edge_gutter() {
        let area = Rect::new(0, 0, 40, 8);
        let mut buf = Buffer::empty(area);
        let styled_lines = lines(3);
        pane(&styled_lines, 3).render(area, &mut buf);

        // Row 1 is the first content row (row 0 is the top border/title).
        assert_eq!(
            buf[(0, 1)].symbol(),
            "l",
            "the first character of the first line must be its own text, \
             not a role-colour bar glyph"
        );
    }

    #[test]
    fn no_scrollbar_glyph_even_when_content_overflows_the_pane() {
        let area = Rect::new(0, 0, 40, 6); // 4 content rows, well under 20 lines
        let mut buf = Buffer::empty(area);
        let styled_lines = lines(20);
        pane(&styled_lines, 20).render(area, &mut buf);

        let right_col = area.width - 1;
        for row in 1..area.height - 1 {
            let sym = buf[(right_col, row)].symbol();
            assert_ne!(sym, "|", "no scrollbar thumb glyph at row {row}");
            assert_ne!(sym, "░", "no scrollbar track glyph at row {row}");
        }
    }

    fn row_text(buf: &Buffer, row: u16) -> String {
        (0..buf.area.width)
            .map(|x| buf[(x, row)].symbol())
            .collect()
    }

    #[test]
    fn a_paused_view_says_how_many_lines_are_below_it_and_only_when_some_are() {
        let area = Rect::new(0, 0, 60, 12); // 10 inner rows, one for the banner
        let styled_lines = lines(40);
        let mut buf = Buffer::empty(area);
        let mut p = pane(&styled_lines, 40);
        p.auto_scroll_paused = true;
        p.render(area, &mut buf);
        let banner = row_text(&buf, 10);
        assert!(banner.contains("31 lines below"), "{banner:?}");

        // Scrolled to the very bottom while paused: nothing below, no banner.
        let mut buf = Buffer::empty(area);
        let mut p = pane(&styled_lines, 40);
        p.auto_scroll_paused = true;
        p.scroll_offset = 30;
        p.render(area, &mut buf);
        assert!(!row_text(&buf, 10).contains("below"));
        assert_eq!(row_text(&buf, 10).trim(), "line 39");
    }
}
