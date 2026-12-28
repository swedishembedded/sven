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
];

fn state_style(state: &str) -> Style {
    Style::default().fg(match state {
        "needs you" => SE_YELLOW,
        "failed" | "cancelled" | "stopped" => BAR_ERROR,
        "completed" | "done" => BAR_USER,
        "running" => BAR_AGENT,
        _ => TEXT_DIM,
    })
}

impl Widget for WorkView<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        Clear.render(area, buf);
        if area.height < 1 || area.width < 20 {
            return;
        }
        let body = area;
        let tree_w = (body.width / 2).clamp(20, 60);
        let tree = Rect::new(body.x, body.y, tree_w, body.height);
        let side = Rect::new(
            body.x + tree_w + 1,
            body.y,
            body.width.saturating_sub(tree_w + 1),
            body.height,
        );

        // A view with no row shows its placeholder instead (PH-1). The state
        // is a column of its own, as wide as the widest state word, so the
        // rows do not move as states change (VQ-1); the label gives way,
        // keeping the item that tells it apart (VQ-2); the progress is in
        // the details.
        let mut lines: Vec<Line> = Vec::new();
        let state_w = STATE_WORDS.iter().map(|w| w.len()).max().unwrap_or(0);
        for (i, r) in self.rows.iter().enumerate() {
            let indent = "  ".repeat(usize::from(r.depth));
            let room = (tree_w as usize).saturating_sub(indent.len() + state_w + 3);
            let style = if i == self.selected {
                Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            let label = cut_label(&r.label, room, self.ascii);
            let pad = " ".repeat(room.saturating_sub(display_width(&label)) + 1);
            lines.push(Line::from(vec![
                Span::styled(if i == self.selected { "> " } else { "  " }, style),
                Span::raw(indent),
                Span::styled(label, style),
                Span::raw(pad),
                Span::styled(r.state.clone(), state_style(&r.state)),
            ]));
        }
        let first = self
            .selected
            .saturating_sub(tree.height.saturating_sub(1) as usize);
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
