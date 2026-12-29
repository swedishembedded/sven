// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The session library (SL-SPEC-004 TUI-13 to TUI-16), drawn over the whole
//! frame: the saved conversations, each with its title, the directory it
//! worked in, where it was started, its labels, when it was last active and
//! its state ("needs you" when something waits in it); a search, filters by
//! state and by this directory; marks for acting on many at once; and, on a
//! wide terminal, a preview of the selected one.
//!
//! It fills the whole frame with no side borders - consistent with the rest
//! of the TUI's "no floating controls" design.

use std::collections::{BTreeSet, HashSet};

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, List, ListItem, ListState, Paragraph, StatefulWidget, Widget},
};

use sven_session_store::{ChatStatus, UnifiedSessionEntry};

use crate::theme::{BAR_AGENT, SE_YELLOW, TEXT, TEXT_DIM};
use crate::width_utils::{cut_end, display_width};

/// Which conversations the library shows by state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StateFilter {
    /// "Chats": every conversation that is not archived.
    #[default]
    Chats,
    /// "All chats": the archived ones too.
    AllChats,
    NeedsYou,
    Active,
    Completed,
    Archived,
}

impl StateFilter {
    /// The next filter, round.
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Chats => Self::AllChats,
            Self::AllChats => Self::NeedsYou,
            Self::NeedsYou => Self::Active,
            Self::Active => Self::Completed,
            Self::Completed => Self::Archived,
            Self::Archived => Self::Chats,
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Chats => "chats",
            Self::AllChats => "all chats",
            Self::NeedsYou => "needs you",
            Self::Active => "active",
            Self::Completed => "completed",
            Self::Archived => "archived",
        }
    }
}

/// What the person is writing at the library's bottom line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    Search,
    Rename,
    /// Labels, separated by commas: replace those of one conversation, or
    /// add to those of the marked ones.
    Label,
    /// `y` deletes the conversations named.
    Delete,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
}

/// The library's state. Entries are pre-sorted newest-first by
/// `sven_session_store::list_all_sessions`; the cursor moves over the ones
/// the search and filters keep.
pub struct SessionPickerState {
    pub list_state: ListState,
    pub query: String,
    pub filter: StateFilter,
    /// The directory the library is narrowed to, when it is.
    pub here: Option<String>,
    /// The ids of the marked conversations.
    pub marked: BTreeSet<String>,
    pub prompt: Option<Prompt>,
    /// The ids of open conversations in which something waits.
    pub needs_you: HashSet<String>,
    /// The selected conversation's preview, a line each.
    pub preview: Vec<String>,
}

impl Default for SessionPickerState {
    fn default() -> Self {
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        Self {
            list_state,
            query: String::new(),
            filter: StateFilter::Chats,
            here: None,
            marked: BTreeSet::new(),
            prompt: None,
            needs_you: HashSet::new(),
            preview: Vec::new(),
        }
    }
}

/// The state of a conversation in a word.
#[must_use]
pub fn state_word(entry: &UnifiedSessionEntry, needs_you: &HashSet<String>) -> &'static str {
    if needs_you.contains(&entry.session_id) {
        return "needs you";
    }
    match entry.status {
        ChatStatus::Active => "active",
        ChatStatus::Completed => "completed",
        ChatStatus::Archived => "archived",
    }
}

impl SessionPickerState {
    fn keeps(&self, e: &UnifiedSessionEntry) -> bool {
        let by_state = match self.filter {
            StateFilter::Chats => e.status != ChatStatus::Archived,
            StateFilter::AllChats => true,
            StateFilter::NeedsYou => self.needs_you.contains(&e.session_id),
            StateFilter::Active => e.status == ChatStatus::Active,
            StateFilter::Completed => e.status == ChatStatus::Completed,
            StateFilter::Archived => e.status == ChatStatus::Archived,
        };
        let by_place = self
            .here
            .as_ref()
            .is_none_or(|dir| e.working_directory.as_ref() == Some(dir));
        let query = self.query.trim().to_lowercase();
        let by_query = query.is_empty()
            || e.title.to_lowercase().contains(&query)
            || e.labels.iter().any(|l| l.contains(&query))
            || e.working_directory
                .as_deref()
                .is_some_and(|d| d.to_lowercase().contains(&query))
            || e.origin.as_deref().is_some_and(|o| o.contains(&query));
        by_state && by_place && by_query
    }

    /// The entries the search and filters keep, in order.
    #[must_use]
    pub fn shown<'a>(&self, entries: &'a [UnifiedSessionEntry]) -> Vec<&'a UnifiedSessionEntry> {
        entries.iter().filter(|e| self.keeps(e)).collect()
    }

    pub fn select_next(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        let current = self.list_state.selected().unwrap_or(0);
        self.list_state.select(Some((current + 1) % len));
    }

    pub fn select_prev(&mut self, len: usize) {
        if len == 0 {
            return;
        }
        let current = self.list_state.selected().unwrap_or(0);
        self.list_state
            .select(Some(if current == 0 { len - 1 } else { current - 1 }));
    }

    /// The entry at the cursor, among those shown.
    pub fn selected<'a>(
        &self,
        entries: &'a [UnifiedSessionEntry],
    ) -> Option<&'a UnifiedSessionEntry> {
        let shown = self.shown(entries);
        self.list_state
            .selected()
            .and_then(|i| shown.get(i).copied())
    }

    /// The ids an action applies to: the marked ones, or the selected one.
    #[must_use]
    pub fn targets(&self, entries: &[UnifiedSessionEntry]) -> Vec<String> {
        if self.marked.is_empty() {
            self.selected(entries)
                .map(|e| vec![e.session_id.clone()])
                .unwrap_or_default()
        } else {
            self.marked.iter().cloned().collect()
        }
    }
}

/// The library's state in a few words, for its pane's title: how many of
/// the conversations show, and the filters, search and marks that choose
/// them.
#[must_use]
pub fn describe(state: &SessionPickerState, entries: &[UnifiedSessionEntry]) -> String {
    let mut filters = vec![state.filter.name().to_string()];
    filters.extend(
        state
            .here
            .as_deref()
            .map(|d| format!("in {}", place(Some(d)))),
    );
    if !state.query.is_empty() {
        filters.push(format!("\"{}\"", state.query));
    }
    if !state.marked.is_empty() {
        filters.push(format!("{} marked", state.marked.len()));
    }
    format!(
        "{} of {} ({})",
        state.shown(entries).len(),
        entries.len(),
        filters.join(", ")
    )
}

/// The last part of a directory, for a row.
fn place(dir: Option<&str>) -> String {
    dir.and_then(|d| std::path::Path::new(d).file_name())
        .map_or(String::new(), |n| n.to_string_lossy().into_owned())
}

/// The session library in a pane's content area.
pub struct SessionPickerOverlay<'a> {
    pub entries: &'a [UnifiedSessionEntry],
    pub state: &'a mut SessionPickerState,
    /// Cuts end with `...` rather than `…`.
    pub ascii: bool,
}

/// The list's part of the library's body, and the preview's beside it on a
/// wide one.
fn parts(body: Rect) -> (Rect, Option<Rect>) {
    if body.width >= 140 {
        let w = body.width * 3 / 5;
        (
            Rect::new(body.x, body.y, w, body.height),
            Some(Rect::new(
                body.x + w + 1,
                body.y,
                body.width - w - 1,
                body.height,
            )),
        )
    } else {
        (body, None)
    }
}

/// The widths of a list's columns, from its width and the rows it shows.
struct Columns {
    title: usize,
    meta: usize,
    time_format: &'static str,
}

impl Columns {
    fn of(shown: &[&UnifiedSessionEntry], width: u16) -> Self {
        // The highlight, mark, state and time take 34 columns; the title gets
        // at least 20 of the rest, the details what they need of the others.
        // A narrow list shows the time without its year, never cut (VQ-2).
        const TITLE_MIN: usize = 20;
        let short_time = usize::from(width) < 34 + TITLE_MIN;
        let (fixed, time_format) = if short_time {
            (29, "%m-%d %H:%M")
        } else {
            (34, "%Y-%m-%d %H:%M")
        };
        let room = (width as usize).saturating_sub(fixed);
        // The details give way first, all of them when fewer than a few
        // columns are left for them (SL-SPEC-012 VQ-2).
        const META_MIN: usize = 8;
        let meta = shown
            .iter()
            .map(|e| display_width(&meta_of(e)))
            .max()
            .unwrap_or(0)
            .min(room.saturating_sub(TITLE_MIN));
        let meta = if meta < META_MIN { 0 } else { meta };
        Self {
            title: room.saturating_sub(meta).max(10),
            meta,
            time_format,
        }
    }

    /// A row's columns as drawn: the title padded to its column, the state,
    /// the time and the details.
    fn row(&self, entry: &UnifiedSessionEntry, word: &str, ascii: bool) -> [String; 4] {
        let title = cut_end(&entry.title, self.title, ascii);
        let pad = " ".repeat(self.title.saturating_sub(display_width(&title)));
        [
            format!("{title}{pad}"),
            format!("  {word:<9}"),
            format!("  {}  ", entry.updated_at.format(self.time_format)),
            cut_end(&meta_of(entry), self.meta, ascii),
        ]
    }
}

/// A conversation's details: where it ran, where it came from, its labels.
fn meta_of(entry: &UnifiedSessionEntry) -> String {
    let mut meta = vec![place(entry.working_directory.as_deref())];
    meta.extend(entry.origin.clone());
    meta.extend(entry.labels.iter().map(|l| format!("#{l}")));
    meta.into_iter()
        .filter(|m| !m.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The rows of the library drawn in `area` as a text area (TXT-1, TXT-2):
/// each row as it shows, without the highlight and the mark before it.
pub fn rows_text(
    state: &SessionPickerState,
    entries: &[UnifiedSessionEntry],
    area: Rect,
    ascii: bool,
) -> Option<crate::windows::selection::TextArea> {
    let shown = state.shown(entries);
    if shown.is_empty() || area.height < 1 {
        return None;
    }
    let body = if state.prompt.is_some() {
        Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1))
    } else {
        area
    };
    let (list, _) = parts(body);
    let columns = Columns::of(&shown, list.width);
    Some(crate::windows::selection::TextArea {
        rect: list,
        wrapped: Vec::new(),
        lines: shown
            .iter()
            .map(|e| {
                columns
                    .row(e, state_word(e, &state.needs_you), ascii)
                    .concat()
                    .trim_end()
                    .to_string()
            })
            .collect(),
        first: state.list_state.offset(),
        // The highlight symbol and the mark: "▶+ ".
        indent: 3,
        margins: Vec::new(),
        holes: Vec::new(),
    })
}

impl Widget for SessionPickerOverlay<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Clear.render(area, buf);
        if area.height < 1 {
            return;
        }
        let state = self.state;
        let shown = state.shown(self.entries);

        // The bottom row is where the person writes, while they do; the
        // pane's title names the library and its filters (VIEW-6).
        let body = match &state.prompt {
            Some(p) => {
                let label = match p.kind {
                    PromptKind::Search => "search: ",
                    PromptKind::Rename => "new title: ",
                    PromptKind::Label => "labels, comma separated: ",
                    PromptKind::Delete => "delete? y to confirm: ",
                };
                Paragraph::new(Line::from(vec![
                    Span::styled(label, Style::default().fg(BAR_AGENT)),
                    Span::styled(p.text.clone(), Style::default().fg(TEXT)),
                ]))
                .render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
                Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1))
            }
            None => area,
        };
        let (list, side) = parts(body);

        // An empty library shows its placeholder instead (PH-1); a search
        // or a filter that keeps nothing says so in the list.
        if shown.is_empty() {
            Paragraph::new(Line::from(Span::styled(
                "  No conversation matches.",
                Style::default().fg(TEXT_DIM),
            )))
            .render(list, buf);
            return;
        }

        let columns = Columns::of(&shown, list.width);
        let items: Vec<ListItem> = shown
            .iter()
            .map(|entry| {
                let marked = state.marked.contains(&entry.session_id);
                let word = state_word(entry, &state.needs_you);
                let [title, state_col, when, meta] = columns.row(entry, word, self.ascii);
                ListItem::new(Line::from(vec![
                    Span::styled(
                        if marked { "+ " } else { "  " },
                        Style::default().fg(BAR_AGENT),
                    ),
                    Span::styled(title, Style::default().fg(TEXT)),
                    Span::styled(
                        state_col,
                        Style::default().fg(if word == "needs you" {
                            SE_YELLOW
                        } else {
                            TEXT_DIM
                        }),
                    ),
                    Span::styled(when, Style::default().fg(TEXT_DIM)),
                    Span::styled(meta, Style::default().fg(TEXT_DIM)),
                ]))
            })
            .collect();
        StatefulWidget::render(
            List::new(items)
                .highlight_style(
                    Style::default()
                        .bg(Color::Rgb(40, 50, 70))
                        .fg(BAR_AGENT)
                        .add_modifier(Modifier::BOLD),
                )
                .highlight_symbol("\u{25b6}"),
            list,
            buf,
            &mut state.list_state,
        );
        if let Some(side) = side {
            let lines: Vec<Line> = state
                .preview
                .iter()
                .map(|l| Line::styled(l.clone(), Style::default().fg(TEXT_DIM)))
                .collect();
            Paragraph::new(lines)
                .wrap(ratatui::widgets::Wrap { trim: false })
                .render(side, buf);
        }
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use std::path::PathBuf;

    fn entry(title: &str) -> UnifiedSessionEntry {
        UnifiedSessionEntry {
            session_id: title.to_string(),
            path: PathBuf::from(format!("/sessions/{title}.json")),
            title: title.to_string(),
            status: sven_session_store::ChatStatus::Completed,
            parent_session_id: None,
            usage: None,
            updated_at: Utc::now(),
            is_legacy: false,
            working_directory: None,
            origin: None,
            labels: Vec::new(),
        }
    }

    /// TUI-15: the search matches titles and labels, and the filters keep
    /// the conversations in a state or this directory; marks make the
    /// targets of an action.
    #[test]
    fn search_filters_and_marks_choose_the_rows() {
        let mut a = entry("Harbour sensor");
        a.labels = vec!["pilot".into()];
        a.working_directory = Some("/work/harbour".into());
        let mut b = entry("Release notes");
        b.status = sven_session_store::ChatStatus::Active;
        let entries = vec![a, b];
        let mut s = SessionPickerState {
            query: "pilot".into(),
            ..SessionPickerState::default()
        };
        assert_eq!(s.shown(&entries).len(), 1);
        s.query.clear();
        s.filter = StateFilter::Active;
        assert_eq!(s.shown(&entries)[0].title, "Release notes");
        s.filter = StateFilter::NeedsYou;
        s.needs_you.insert("Harbour sensor".into());
        assert_eq!(s.shown(&entries)[0].title, "Harbour sensor");
        assert_eq!(state_word(&entries[0], &s.needs_you), "needs you");
        s.filter = StateFilter::AllChats;
        s.here = Some("/work/harbour".into());
        assert_eq!(s.shown(&entries).len(), 1);
        s.here = None;
        assert_eq!(s.targets(&entries), ["Harbour sensor"]);
        s.marked.insert("Release notes".into());
        assert_eq!(s.targets(&entries), ["Release notes"]);
    }

    /// ARC-13: "Chats" leaves the archived out, "All chats" and "Archived"
    /// show them.
    #[test]
    fn chats_leave_the_archive_out_and_all_chats_bring_it_back() {
        let mut archived = entry("old");
        archived.status = ChatStatus::Archived;
        let live = entry("new");
        let entries = vec![archived, live];
        let mut s = SessionPickerState::default();
        assert_eq!(s.shown(&entries).len(), 1);
        s.filter = StateFilter::AllChats;
        assert_eq!(s.shown(&entries).len(), 2);
        s.filter = StateFilter::Archived;
        assert_eq!(s.shown(&entries).len(), 1);
    }

    #[test]
    fn default_state_selects_first() {
        let s = SessionPickerState::default();
        assert_eq!(s.list_state.selected(), Some(0));
    }

    #[test]
    fn select_next_wraps_around() {
        let mut s = SessionPickerState::default();
        s.select_next(2);
        assert_eq!(s.list_state.selected(), Some(1));
        s.select_next(2);
        assert_eq!(s.list_state.selected(), Some(0));
    }

    #[test]
    fn select_prev_wraps_around() {
        let mut s = SessionPickerState::default();
        s.select_prev(2);
        assert_eq!(s.list_state.selected(), Some(1));
    }

    #[test]
    fn select_on_empty_does_not_panic() {
        let mut s = SessionPickerState::default();
        s.select_next(0);
        s.select_prev(0);
    }

    #[test]
    fn selected_returns_the_entry_at_the_cursor() {
        let entries = vec![entry("first"), entry("second")];
        let mut s = SessionPickerState::default();
        s.select_next(entries.len());
        assert_eq!(
            s.selected(&entries).map(|e| e.title.as_str()),
            Some("second")
        );
    }

    #[test]
    fn render_fills_full_width_with_no_side_border_glyphs() {
        let area = Rect::new(0, 0, 60, 10);
        let mut buf = Buffer::empty(area);
        let entries = vec![entry("Fix the flaky test")];
        let mut state = SessionPickerState::default();
        SessionPickerOverlay {
            entries: &entries,
            state: &mut state,
            ascii: false,
        }
        .render(area, &mut buf);

        // Row 1 (the first list row) must not carry a left/right border glyph
        // - the picker is full-screen, not a bordered box.
        let left = buf[(0, 1)].symbol();
        let right = buf[(area.width - 1, 1)].symbol();
        assert_ne!(left, "\u{2502}");
        assert_ne!(right, "\u{2502}");
    }

    #[test]
    fn a_search_that_keeps_nothing_says_so() {
        let area = Rect::new(0, 0, 60, 10);
        let mut buf = Buffer::empty(area);
        let entries = vec![entry("Harbour sensor")];
        let mut state = SessionPickerState {
            query: "release".into(),
            ..SessionPickerState::default()
        };
        SessionPickerOverlay {
            entries: &entries,
            state: &mut state,
            ascii: false,
        }
        .render(area, &mut buf);

        // The pane's title row is above the content: the first row says it.
        let mut row = String::new();
        for x in 0..area.width {
            row.push_str(buf[(x, 0)].symbol());
        }
        assert!(row.contains("No conversation matches"), "{row}");
    }
}
