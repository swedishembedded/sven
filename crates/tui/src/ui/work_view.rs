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
use crate::width_utils::truncate_to_width_exact;

/// The view while it is open: only the selection; the rows are read from
/// the model at each frame, so the tree is always current.
#[derive(Debug, Clone, Default)]
pub(crate) struct WorkState {
    pub selected: usize,
}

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

pub(crate) struct WorkView<'a> {
    /// `WORK`, `ATTENTION`.
    pub title: &'a str,
    /// What the view says with no row.
    pub empty: &'a str,
    pub rows: &'a [ViewRow],
    pub selected: usize,
    pub actions: &'a [ActionLine],
    pub hint: &'a str,
}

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
        if area.height < 3 || area.width < 20 {
            return;
        }
        let waiting = self.rows.iter().filter(|r| r.state == "needs you").count();
        let title = if waiting > 0 {
            format!(
                " {}  {} rows, {waiting} need you ",
                self.title,
                self.rows.len()
            )
        } else {
            format!(" {}  {} rows ", self.title, self.rows.len())
        };
        Paragraph::new(Line::styled(
            title,
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ))
        .render(Rect::new(area.x, area.y, area.width, 1), buf);
        Paragraph::new(Line::styled(
            self.hint.to_string(),
            Style::default().fg(TEXT_DIM),
        ))
        .render(Rect::new(area.x, area.bottom() - 1, area.width, 1), buf);
        let body = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
        let tree_w = (body.width / 2).clamp(20, 60);
        let tree = Rect::new(body.x, body.y, tree_w, body.height);
        let side = Rect::new(
            body.x + tree_w + 1,
            body.y,
            body.width.saturating_sub(tree_w + 1),
            body.height,
        );

        let mut lines: Vec<Line> = Vec::new();
        if self.rows.is_empty() {
            lines.push(Line::styled(
                format!("  {}", self.empty),
                Style::default().fg(TEXT_DIM),
            ));
        }
        for (i, r) in self.rows.iter().enumerate() {
            let indent = "  ".repeat(usize::from(r.depth));
            let tail = match &r.progress {
                Some(p) => format!("  {}, {p}", r.state),
                None => format!("  {}", r.state),
            };
            let room = (tree_w as usize).saturating_sub(indent.len() + tail.len() + 2);
            let style = if i == self.selected {
                Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(TEXT)
            };
            lines.push(Line::from(vec![
                Span::styled(if i == self.selected { "> " } else { "  " }, style),
                Span::raw(indent),
                Span::styled(truncate_to_width_exact(&r.label, room), style),
                Span::styled(tail, state_style(&r.state)),
            ]));
        }
        let first = self
            .selected
            .saturating_sub(tree.height.saturating_sub(1) as usize);
        if self.rows.is_empty() {
            Paragraph::new(lines)
                .wrap(ratatui::widgets::Wrap { trim: true })
                .render(tree, buf);
        } else {
            Paragraph::new(lines)
                .scroll((first as u16, 0))
                .render(tree, buf);
        }

        let mut lines: Vec<Line> = Vec::new();
        if let Some(r) = self.rows.get(self.selected) {
            lines.push(Line::styled(
                r.label.clone(),
                Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
            ));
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
