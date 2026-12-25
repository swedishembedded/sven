// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Cards in the transcript (SL-SPEC-004 TUI-8, TUI-11): the typed objects a
//! tool's result named (`sven_interaction::entities`), drawn as one line
//! each under the tool's row, and in full when the row is opened: their
//! state in a word, their fields, their link and their actions.

use std::collections::HashMap;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use sven_interaction::Entity;

use crate::theme::{BAR_AGENT, TEXT, TEXT_DIM};

/// The cards of a snapshot by the tool call that named them.
pub(crate) fn by_call(entities: Vec<Entity>) -> HashMap<String, Vec<Entity>> {
    let mut out: HashMap<String, Vec<Entity>> = HashMap::new();
    for e in entities {
        if let Some(call) = e.call.clone() {
            out.entry(call).or_default().push(e);
        }
    }
    out
}

/// A kind in words: `LoopRun` as `loop run`.
fn kind_name(e: &Entity) -> String {
    let mut name = String::new();
    for (i, c) in format!("{:?}", e.kind).chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            name.push(' ');
        }
        name.push(c.to_ascii_lowercase());
    }
    name
}

/// One line for each card, under its tool's row.
pub(crate) fn card_lines(cards: &[Entity], ascii: bool) -> Vec<Line<'static>> {
    let mark = if ascii { "*" } else { "\u{25c6}" };
    cards
        .iter()
        .map(|e| {
            let mut spans = vec![
                Span::styled(format!("    {mark} "), Style::default().fg(BAR_AGENT)),
                Span::styled(format!("{}  ", kind_name(e)), Style::default().fg(TEXT_DIM)),
                Span::styled(
                    e.title.clone(),
                    Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
                ),
            ];
            if !e.summary.is_empty() {
                spans.push(Span::styled(
                    format!("  {}", e.summary),
                    Style::default().fg(TEXT_DIM),
                ));
            }
            if !e.state.is_empty() {
                spans.push(Span::styled(
                    format!("  {}", e.state),
                    Style::default().fg(BAR_AGENT),
                ));
            }
            Line::from(spans)
        })
        .collect()
}

/// The cards in full, for the opened tool.
pub(crate) fn card_details(cards: &[Entity]) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for e in cards {
        out.push(Line::default());
        out.push(Line::styled(
            format!("{}: {}", kind_name(e), e.title),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ));
        for (label, value) in std::iter::once(("state", e.state.as_str()))
            .chain(std::iter::once(("summary", e.summary.as_str())))
            .filter(|(_, v)| !v.is_empty())
        {
            out.push(Line::raw(format!("  {label}: {value}")));
        }
        for (label, value) in &e.fields {
            out.push(Line::raw(format!("  {label}: {value}")));
        }
        if let Some(link) = &e.link {
            out.push(Line::raw(format!("  link: {link}")));
        }
        if !e.actions.is_empty() {
            let names: Vec<String> = e
                .actions
                .iter()
                .map(|a| format!("{a:?}").to_lowercase())
                .collect();
            out.push(Line::styled(
                format!("  actions: {}", names.join(", ")),
                Style::default().fg(TEXT_DIM),
            ));
        }
    }
    out
}
