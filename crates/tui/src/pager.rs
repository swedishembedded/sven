// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Widget},
};

use crate::keys::Action;
use crate::markdown::StyledLines;
use crate::theme::BG_ELEVATED;

/// What the pager wants the app to do after handling a key.
pub enum PagerAction {
    /// Close the pager and return to normal mode.
    Close,
    /// Open the inline search bar and navigate forward (`/` in vim).
    OpenSearch,
    /// Open the inline search bar and navigate backward (`?` in vim).
    OpenSearchBackward,
    /// Navigate to next search match (app updates search, then calls
    /// `scroll_to_line` with the new match).
    SearchNext,
    /// Navigate to previous search match.
    SearchPrev,
    /// Copy this text to the clipboard (`y`, when the pager carries one).
    Copy(String),
    /// Key was handled internally; nothing else needed.
    Handled,
}

/// Full-screen pager overlay with vim-style navigation.
///
/// The pager displays the current chat lines in a full-screen buffer.
/// `j`/`k`, `Ctrl+u`/`d`, `Ctrl+b`/`f`, `g`/`G`, page-keys, `Home`/`End`
/// all work as in vim/less.  `/`, `n`, `N` are forwarded to the app's
/// search machinery.  `q`/`Esc` closes the overlay.
pub struct PagerOverlay {
    lines: StyledLines,
    pub scroll_offset: usize,
    /// Detect `gg` sequence.
    /// Cached visible content height from the last render frame, used for
    /// computing half-page and full-page scroll amounts.
    pub last_visible_height: usize,
    /// Title shown in the header bar (e.g. "TRANSCRIPT", "SKILLS").
    title: String,
    /// What `y` copies (a sign-in link), when the pager has something to copy.
    copy_text: Option<String>,
}

impl PagerOverlay {
    /// Create a new pager that starts scrolled to the bottom (most recent content).
    pub fn new(lines: StyledLines) -> Self {
        Self {
            lines,
            scroll_offset: usize::MAX,
            last_visible_height: 24,
            title: "TRANSCRIPT".to_string(),
            copy_text: None,
        }
    }

    /// Create a new pager with a custom header title.
    pub fn with_title(lines: StyledLines, title: impl Into<String>) -> Self {
        Self {
            lines,
            scroll_offset: usize::MAX,
            last_visible_height: 24,
            title: title.into(),
            copy_text: None,
        }
    }

    /// Let `y` copy `text` to the clipboard (shown in the key hints).
    #[must_use]
    pub fn with_copy_text(mut self, text: String) -> Self {
        self.copy_text = Some(text);
        self
    }

    /// Replace the displayed lines (e.g. after a chat update while pager is open).
    pub fn set_lines(&mut self, lines: StyledLines) {
        self.lines = lines;
    }

    /// Return a clone of the current lines (used for search indexing).
    pub fn cloned_lines(&self) -> StyledLines {
        self.lines.clone()
    }

    /// The document's title, as its header named it ("TRANSCRIPT").
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether `y` copies something.
    pub fn copies(&self) -> bool {
        self.copy_text.is_some()
    }

    /// The first line shown, for the last height drawn.
    pub fn first_shown(&self) -> usize {
        self.clamped_offset(self.last_visible_height.max(1))
    }

    /// Where the reader is, as a percentage of the document scrolled.
    pub fn percent(&self) -> u8 {
        let visible = self.last_visible_height.max(1);
        let total = self.lines.len();
        if total == 0 || visible >= total {
            return 100;
        }
        let max_scroll = total - visible;
        let pos = self.clamped_offset(visible).min(max_scroll);
        u8::try_from(pos * 100 / max_scroll).unwrap_or(100)
    }

    /// Scroll the pager so that `line` is visible near the top.
    pub fn scroll_to_line(&mut self, line: usize) {
        self.scroll_offset = line;
    }

    /// Returns the clamped scroll offset for the given visible height.
    fn clamped_offset(&self, visible_height: usize) -> usize {
        let max = self.lines.len().saturating_sub(visible_height);
        if self.scroll_offset == usize::MAX {
            max
        } else {
            self.scroll_offset.min(max)
        }
    }

    pub fn scroll_up(&mut self, n: usize) {
        if self.scroll_offset == usize::MAX {
            let max = self.lines.len().saturating_sub(self.last_visible_height);
            self.scroll_offset = max;
        }
        self.scroll_offset = self.scroll_offset.saturating_sub(n);
    }

    pub fn scroll_down(&mut self, n: usize) {
        if self.scroll_offset == usize::MAX {
            return; // already at bottom
        }
        self.scroll_offset = self.scroll_offset.saturating_add(n);
    }

    /// Performs `action` (the key map raised it, `Scope::Pager`); returns
    /// what the app should do beyond scrolling.
    pub fn apply(&mut self, action: &Action) -> PagerAction {
        let half = self.last_visible_height.div_ceil(2);
        let full = self.last_visible_height.max(1);
        match action {
            Action::PagerClose => return PagerAction::Close,
            Action::PagerCopy => {
                if let Some(text) = &self.copy_text {
                    return PagerAction::Copy(text.clone());
                }
            }
            Action::PagerLineDown => self.scroll_down(1),
            Action::PagerLineUp => self.scroll_up(1),
            Action::PagerHalfDown => self.scroll_down(half),
            Action::PagerHalfUp => self.scroll_up(half),
            Action::PagerPageDown => self.scroll_down(full),
            Action::PagerPageUp => self.scroll_up(full),
            Action::PagerTop => self.scroll_offset = 0,
            Action::PagerBottom => self.scroll_offset = usize::MAX,
            Action::PagerSearch => return PagerAction::OpenSearch,
            Action::PagerSearchBackward => return PagerAction::OpenSearchBackward,
            Action::PagerNext => return PagerAction::SearchNext,
            Action::PagerPrev => return PagerAction::SearchPrev,
            _ => {}
        }
        PagerAction::Handled
    }

    /// Draws the pager into `area` and nowhere else.
    ///
    /// `search_matches` and `search_current` come from the viewer's own
    /// `SearchState`; `search_query` highlights the text of the current match.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        search_matches: &[usize],
        search_current: usize,
        search_query: &str,
        search_regex: Option<&regex::Regex>,
    ) {
        // The pane's title row names the document and where the reader is
        // in it, and the status line its keys (SL-SPEC-012 VIEW-6).
        let content_h = area.height;
        let content_area = area;
        self.last_visible_height = content_h as usize;
        Clear.render(area, buf);

        // ── Content ───────────────────────────────────────────────────────────
        let visible_height = content_h as usize;
        let offset = self.clamped_offset(visible_height);

        // Build a set of match lines for O(1) lookup
        let match_set: std::collections::HashSet<usize> = search_matches.iter().copied().collect();
        let current_match_line: Option<usize> = search_matches.get(search_current).copied();

        let visible_lines: Vec<Line<'static>> = (offset..offset + visible_height)
            .map(|i| match self.lines.get(i) {
                Some(line) => {
                    let is_current = !search_query.is_empty() && current_match_line == Some(i);
                    let is_other_match =
                        !search_query.is_empty() && match_set.contains(&i) && !is_current;
                    if is_current {
                        highlight_match_in_line(line.clone(), search_query, search_regex)
                    } else if is_other_match {
                        tint_match_line(line.clone())
                    } else {
                        line.clone()
                    }
                }
                // Lines below content: vim-style `~`
                None => Line::from(Span::styled("~", Style::default().fg(Color::DarkGray))),
            })
            .collect();

        Paragraph::new(visible_lines)
            .style(Style::default().bg(BG_ELEVATED))
            .render(content_area, buf);
    }
}

// ─── Search highlighting helpers ──────────────────────────────────────────────

/// Re-style a line so that occurrences of `query` are shown with a yellow
/// background.  Used for the *current* search match line.
pub(crate) fn highlight_match_in_line(
    line: Line<'static>,
    query: &str,
    re: Option<&regex::Regex>,
) -> Line<'static> {
    let match_style = Style::default()
        .bg(Color::Yellow)
        .fg(Color::Black)
        .add_modifier(Modifier::BOLD);
    let mut new_spans: Vec<Span<'static>> = Vec::new();

    for span in line.spans {
        let text: &str = &span.content;
        let base_style = span.style;

        // Collect match byte ranges in `text`
        let matches: Vec<(usize, usize)> = if let Some(re) = re {
            re.find_iter(text).map(|m| (m.start(), m.end())).collect()
        } else {
            let q = query.to_lowercase();
            let lower = text.to_lowercase();
            let mut ms = Vec::new();
            let mut pos = 0usize;
            while pos < lower.len() {
                match lower[pos..].find(&q) {
                    Some(rel) if !q.is_empty() => {
                        let start = pos + rel;
                        let end = start + q.len();
                        ms.push((start, end));
                        pos = end;
                    }
                    _ => break,
                }
            }
            ms
        };

        let mut last = 0usize;
        for (start, end) in &matches {
            if *start > last {
                new_spans.push(Span::styled(text[last..*start].to_string(), base_style));
            }
            new_spans.push(Span::styled(text[*start..*end].to_string(), match_style));
            last = *end;
        }
        // Remaining text (or full text when there are no matches)
        if last < text.len() {
            new_spans.push(Span::styled(text[last..].to_string(), base_style));
        }
    }

    Line::from(new_spans)
}

/// Apply a subtle background tint to a line that contains a *non-current*
/// search match.
pub(crate) fn tint_match_line(line: Line<'static>) -> Line<'static> {
    let tint = Style::default().bg(Color::DarkGray);
    Line::from(
        line.spans
            .into_iter()
            .map(|s| Span::styled(s.content, s.style.patch(tint)))
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign-in link is cut by the pager's edge on a narrow screen, so `y`
    /// hands the whole address to the clipboard; a pager with nothing to
    /// copy ignores the key.
    #[test]
    fn y_copies_the_whole_link_of_a_pager_that_carries_one() {
        let link = "https://auth.example/authorize?client_id=a&state=b";
        let mut pager = PagerOverlay::new(StyledLines::from(vec![Line::from(link)]))
            .with_copy_text(link.to_string());
        assert!(matches!(pager.apply(&Action::PagerCopy), PagerAction::Copy(t) if t == link));
        let mut plain = PagerOverlay::new(StyledLines::from(vec![Line::from("x")]));
        assert!(!matches!(
            plain.apply(&Action::PagerCopy),
            PagerAction::Copy(_)
        ));
    }
}
