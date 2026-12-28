// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The changes view drawn over the whole frame: the changed files on the
//! left with the lines added and removed and a mark when reviewed, the
//! selected file's diff on the right by hunk, the current hunk's header
//! marked, and the view's keys at the bottom.

use std::path::PathBuf;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Widget},
};

use crate::theme::{BAR_AGENT, BAR_ERROR, BAR_USER, TEXT, TEXT_DIM};
use crate::width_utils::{cut_path, truncate_to_width_exact};

/// One hunk of a file's diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hunk {
    /// The first line of the hunk in the new file.
    pub start: usize,
    /// How many lines of the new file it covers.
    pub len: usize,
    /// The `@@` line, then its lines as the diff writes them.
    pub lines: Vec<String>,
}

/// One changed file as the view shows it.
#[derive(Debug, Clone)]
pub(crate) struct FileDiff {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub reviewed: bool,
    pub hunks: Vec<Hunk>,
    /// Why there is no diff to show, when there is none.
    pub note: Option<String>,
}

/// The view while it is open.
#[derive(Debug, Clone, Default)]
pub(crate) struct ChangesState {
    pub files: Vec<FileDiff>,
    pub selected: usize,
    pub hunk: usize,
    /// Lines the diff pane is scrolled by.
    pub scroll: usize,
    /// The directory the paths are read from.
    pub root: PathBuf,
}

impl ChangesState {
    pub(crate) fn file(&self) -> Option<&FileDiff> {
        self.files.get(self.selected)
    }

    pub(crate) fn current_hunk(&self) -> Option<&Hunk> {
        self.file().and_then(|f| f.hunks.get(self.hunk))
    }

    /// The line of the diff pane where the current hunk starts.
    pub(crate) fn hunk_offset(&self) -> usize {
        self.file().map_or(0, |f| {
            f.hunks.iter().take(self.hunk).map(|h| h.lines.len()).sum()
        })
    }
}

impl ChangesState {
    /// The file rows as text, as a list `width` wide shows them (TXT-2):
    /// the path and the counts, without the selection and review marks
    /// drawn before them.
    pub(crate) fn row_texts(&self, width: u16, ascii: bool) -> Vec<String> {
        self.files
            .iter()
            .map(|f| {
                let (path, counts) = row(f, width, ascii);
                path + &counts
            })
            .collect()
    }

    /// The selected file's diff as text (TXT-2): each line without the
    /// column of the diff's `+`, `-` or space, or its note when it has no
    /// diff.
    pub(crate) fn diff_texts(&self) -> Vec<String> {
        let Some(file) = self.file() else {
            return Vec::new();
        };
        if let Some(note) = &file.note {
            return vec![note.clone()];
        }
        file.hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .map(|l| l.chars().skip(1).collect())
            .collect()
    }

    /// The first file row the list shows in `height` rows: the selected
    /// file stays in view.
    pub(crate) fn first_row(&self, height: u16) -> usize {
        self.selected
            .saturating_sub(height.saturating_sub(1) as usize)
    }
}

/// A file's row in a list `width` wide: its path, cut in its middle so the
/// file's name stays (VQ-2), and its counts.
fn row(file: &FileDiff, width: u16, ascii: bool) -> (String, String) {
    let counts = format!(" +{} -{}", file.added, file.removed);
    let room = (width as usize).saturating_sub(counts.len() + 4);
    (cut_path(&file.path, room, ascii), counts)
}

/// The two parts of the view's area: the list of files and the diff.
pub(crate) fn parts(body: Rect) -> (Rect, Rect) {
    let list_w = (body.width / 3).clamp(24, 48);
    let list = Rect::new(body.x, body.y, list_w.min(body.width), body.height);
    let diff = Rect::new(
        body.x + list_w + 1,
        body.y,
        body.width.saturating_sub(list_w + 1),
        body.height,
    );
    (list, diff)
}

pub(crate) struct ChangesView<'a> {
    pub state: &'a ChangesState,
    pub ascii: bool,
}

impl Widget for ChangesView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Clear.render(area, buf);
        if area.height < 1 || area.width < 20 {
            return;
        }
        let state = self.state;
        // A view with no file shows its placeholder instead (PH-1).
        let (list, diff) = parts(area);
        let list_w = list.width;

        let mark = if self.ascii { "v" } else { "\u{2713}" };
        let lines: Vec<Line> = state
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let (path, counts) = row(f, list_w, self.ascii);
                let style = if i == state.selected {
                    Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(TEXT)
                };
                Line::from(vec![
                    Span::styled(if i == state.selected { "> " } else { "  " }, style),
                    Span::styled(
                        if f.reviewed { mark } else { " " },
                        Style::default().fg(BAR_USER),
                    ),
                    Span::raw(" "),
                    Span::styled(path, style),
                    Span::styled(counts, Style::default().fg(TEXT_DIM)),
                ])
            })
            .collect();
        let first = state.first_row(list.height);
        Paragraph::new(lines)
            .scroll((first as u16, 0))
            .render(list, buf);

        let Some(file) = state.file() else {
            return;
        };
        if let Some(note) = &file.note {
            Paragraph::new(Line::styled(note.clone(), Style::default().fg(TEXT_DIM)))
                .render(diff, buf);
            return;
        }
        let current = state.hunk_offset();
        let lines: Vec<Line> = file
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .enumerate()
            .map(|(i, l)| {
                let style = match l.chars().next() {
                    Some('@') if i == current => Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED),
                    Some('@') => Style::default().fg(Color::Cyan),
                    Some('+') => Style::default().fg(BAR_USER),
                    Some('-') => Style::default().fg(BAR_ERROR),
                    _ => Style::default().fg(TEXT),
                };
                Line::styled(truncate_to_width_exact(l, diff.width as usize), style)
            })
            .collect();
        Paragraph::new(lines)
            .scroll((state.scroll.min(u16::MAX as usize) as u16, 0))
            .render(diff, buf);
    }
}
