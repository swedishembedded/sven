// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements human oversight of autonomous agent work for
// its clients. If your team needs expertise in interfaces that ask a person
// only when a decision is theirs then you can procure our services by sending
// an email to info@swedishembedded.com.
//! One line above the input box naming what waits for the person
//! (SL-SPEC-004 TUI-10): shown only while something does.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};

use crate::theme::{BAR_THINKING, BG_ELEVATED, TEXT_DIM};

pub struct AttentionBar<'a> {
    /// What waits first, in words (the interaction model's summary).
    pub first: &'a str,
    /// How many more wait.
    pub more: usize,
    /// How to answer, in keys (empty when the item is answered elsewhere).
    pub hint: &'a str,
    pub ascii: bool,
}

impl Widget for AttentionBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let mark = if self.ascii { "!" } else { "⚑" };
        let mut spans = vec![Span::styled(
            format!(" {mark} {}", self.first),
            Style::default()
                .fg(BAR_THINKING)
                .add_modifier(Modifier::BOLD),
        )];
        if self.more > 0 {
            spans.push(Span::styled(
                format!("  +{} more", self.more),
                Style::default().fg(TEXT_DIM),
            ));
        }
        if !self.hint.is_empty() {
            spans.push(Span::styled(
                format!("  · {}", self.hint),
                Style::default().fg(TEXT_DIM),
            ));
        }
        Paragraph::new(Line::from(spans))
            .style(Style::default().bg(BG_ELEVATED))
            .render(area, buf);
    }
}
