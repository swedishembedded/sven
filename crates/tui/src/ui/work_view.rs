// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A tree view drawn over the whole frame, for the work view and the
//! attention view: the rows on the left, each with its state and progress,
//! and on the right the selected row's details and every action with its
//! key or the reason it is not available here.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, Widget},
};
use sven_interaction::actions::Availability;

use crate::theme::{BAR_AGENT, BAR_ERROR, BAR_USER, SE_YELLOW, TEXT, TEXT_DIM};
use crate::width_utils::{cut_label, display_width};

/// One row as a tree view draws it.
#[derive(Debug, Clone)]
pub(crate) struct ViewRow {
    pub depth: u8,
    pub label: String,
    pub state: String,
    pub progress: Option<String>,
    pub detail: Vec<String>,
}

impl From<sven_interaction::WorkRow> for ViewRow {
    fn from(r: sven_interaction::WorkRow) -> Self {
        Self {
            depth: r.depth,
            label: r.label,
            state: r.state,
            progress: r.progress,
            detail: r.detail,
        }
    }
}

/// One action as the view lists it: its name, and its key or its reason.
pub(crate) struct ActionLine {
    pub name: String,
    pub key: Option<String>,
    pub availability: Availability,
}

/// The tree and the details, in a pane's content area: the pane's title
/// row names the view and its state, and the status line its keys
/// (SL-SPEC-012 VIEW-6).
pub(crate) struct WorkView<'a> {
    pub ascii: bool,
    pub rows: &'a [ViewRow],
    pub selected: usize,
    pub actions: &'a [ActionLine],
}

/// The state of a tree in a few words, for its pane's title: how many rows
/// wait for the person (CHR-3).
pub(crate) fn waiting_words(rows: &[ViewRow]) -> String {
    match rows.iter().filter(|r| r.state == "needs you").count() {
        0 => String::new(),
        1 => "1 needs you".into(),
        n => format!("{n} need you"),
    }
}

/// Every word a row's state can be (`sven_interaction::WorkRow::state`):
/// the state column is as wide as the widest (VQ-1).
const STATE_WORDS: &[&str] = &[
    "running",
    "paused",
    "completed",
    "failed",
    "retried",
    "cancelled",
    "superseded",
    "stopped",
    "done",
    "needs you",
    "pending",
    "waiting",
    "checking",
    "repairing",
    "skipped",
];

fn state_style(state: &str) -> Style {
    Style::default().fg(match state {
        "needs you" => SE_YELLOW,
        "failed" | "cancelled" | "stopped" => BAR_ERROR,
        "completed" | "done" => BAR_USER,
        "running" | "checking" | "repairing" => BAR_AGENT,
        _ => TEXT_DIM,
    })
}

/// The tree's part of the view's area, and the details' part beside it.
fn parts(body: Rect) -> (Rect, Rect) {
    let tree_w = (body.width / 2).clamp(20, 60).min(body.width);
    let tree = Rect::new(body.x, body.y, tree_w, body.height);
    let side = Rect::new(
        body.x + tree_w + 1,
        body.y,
        body.width.saturating_sub(tree_w + 1),
        body.height,
    );
    (tree, side)
}

/// The width of the state column: the widest state word (VQ-1).
fn state_width() -> usize {
    STATE_WORDS.iter().map(|w| w.len()).max().unwrap_or(0)
}

/// A row as a tree `tree_w` wide shows it after its indent: its label, cut
/// so the item that tells it apart stays (VQ-2), padded to the state
/// column, then the state.
fn row_parts(r: &ViewRow, tree_w: u16, ascii: bool) -> (String, String) {
    let indent = 2 * usize::from(r.depth);
    let room = (tree_w as usize).saturating_sub(indent + state_width() + 3);
    let label = cut_label(&r.label, room, ascii);
    let pad = " ".repeat(room.saturating_sub(display_width(&label)) + 1);
    (label + &pad, r.state.clone())
}

/// The first row the tree shows in `height` rows: the selected one stays
/// in view.
fn first_row(selected: usize, height: u16) -> usize {
    selected.saturating_sub(height.saturating_sub(1) as usize)
}

/// The tree's rows as a text area of the view drawn in `area` (TXT-1,
/// TXT-2): each row's label and state, without the selection mark and the
/// indent of the tree.
pub(crate) fn tree_text(
    area: Rect,
    rows: &[ViewRow],
    selected: usize,
    ascii: bool,
) -> Option<crate::windows::selection::TextArea> {
    if rows.is_empty() || area.height < 1 || area.width < 20 {
        return None;
    }
    let (tree, _) = parts(area);
    Some(crate::windows::selection::TextArea {
        rect: tree,
        wrapped: Vec::new(),
        lines: rows
            .iter()
            .map(|r| {
                let (label, state) = row_parts(r, tree.width, ascii);
                label + &state
            })
            .collect(),
        first: first_row(selected, tree.height),
        // The selection mark: "> ".
        indent: 2,
        margins: rows.iter().map(|r| 2 * u16::from(r.depth)).collect(),
        holes: Vec::new(),
    })
}

impl Widget for WorkView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Clear.render(area, buf);
        if area.height < 1 || area.width < 20 {
            return;
        }
        let (tree, side) = parts(area);

        // A view with no row shows its placeholder instead (PH-1). The state
        // is a column of its own, as wide as the widest state word, so the
        // rows do not move as states change (VQ-1); the label gives way,
        // keeping the item that tells it apart (VQ-2); the progress is in
        // the details.
        let mut lines: Vec<Line> = Vec::new();
        for (i, r) in self.rows.iter().enumerate() {
            let indent = "  ".repeat(usize::from(r.depth));
            let style = if i == self.selected {
                Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            let (label, state) = row_parts(r, tree.width, self.ascii);
            lines.push(Line::from(vec![
                Span::styled(if i == self.selected { "> " } else { "  " }, style),
                Span::raw(indent),
                Span::styled(label, style),
                Span::styled(state, state_style(&r.state)),
            ]));
        }
        let first = first_row(self.selected, tree.height);
        Paragraph::new(lines)
            .scroll((first as u16, 0))
            .render(tree, buf);

        let mut lines: Vec<Line> = Vec::new();
        if let Some(r) = self.rows.get(self.selected) {
            lines.push(Line::styled(
                r.label.clone(),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ));
            if let Some(progress) = &r.progress {
                lines.push(Line::styled(
                    format!("{}, {progress}", r.state),
                    Style::default().fg(TEXT_DIM),
                ));
            }
            for d in &r.detail {
                lines.push(Line::styled(d.clone(), Style::default().fg(TEXT_DIM)));
            }
            lines.push(Line::raw(""));
        }
        for a in self.actions {
            lines.push(match (&a.key, a.availability.available) {
                (Some(key), true) => Line::from(vec![
                    Span::styled(format!("{key:>3} "), Style::default().fg(BAR_AGENT)),
                    Span::styled(a.name.clone(), Style::default().fg(TEXT)),
                ]),
                (None, true) => Line::styled(
                    format!("    {}: type it in the input box", a.name),
                    Style::default().fg(TEXT),
                ),
                (_, false) => Line::styled(
                    format!(
                        "    {}: {}",
                        a.name,
                        a.availability.reason.as_deref().unwrap_or("not available")
                    ),
                    Style::default().fg(TEXT_DIM),
                ),
            });
        }
        Paragraph::new(lines)
            .wrap(ratatui::widgets::Wrap { trim: false })
            .render(side, buf);
    }
}
