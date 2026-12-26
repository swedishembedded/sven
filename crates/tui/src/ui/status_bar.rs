// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Status bar widget - single top row showing model, mode, context, and
//! context-sensitive key hints.

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use sven_vocab::AgentMode;

use crate::theme::{
    ctx_bar, ctx_style, mode_style, sep, spinner_char, BAR_AGENT, BAR_THINKING, BAR_TOOL,
    BG_ELEVATED, BORDER_DIM, SE_YELLOW, TEXT_DIM,
};

// ── StatusBar widget ──────────────────────────────────────────────────────────

/// Top-of-screen status bar.
pub struct StatusBar<'a> {
    pub model_name: &'a str,
    pub mode: AgentMode,
    pub context_pct: u8,
    /// Context window fill percentage derived from total_context_tokens.
    pub total_context_pct: u8,
    /// Current context window size in tokens (latest turn's prompt size).
    pub total_context_tokens: u32,
    /// Cumulative output tokens across all completed turns in this session.
    pub total_output_tokens: u32,
    /// Total cost in USD from API responses (including subagent descendants).
    pub total_cost_usd: f64,
    pub cache_hit_pct: u8,
    pub agent_busy: bool,
    pub current_tool: Option<&'a str>,
    pub ascii: bool,
    /// Current spinner frame (0-9); incremented on each streaming event.
    pub spinner_frame: u8,
    /// Live approximate output token count while generating (chars/4).
    /// Zero once the provider's exact output count has been received.
    pub streaming_tokens: u32,
    /// The conversation's summary, when it says more than the spinner
    /// (SL-SPEC-004 TUI-7).
    pub summary: Option<&'a str>,
    /// The keys of the pane in focus, from the key map.
    pub hint: &'a str,
    /// Whether the session is recorded on the server or kept on this
    /// machine (SL-SPEC-004 SEC-2, SEC-3), shown from the start; none for a
    /// surface that does not say.
    pub record: Option<&'a str>,
}

/// Format a token count compactly: raw below 1000, "Xk" below 1M, "X.XM" above.
fn fmt_tokens(n: u32) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f32 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{}k", n / 1_000)
    } else {
        format!("{n}")
    }
}

impl Widget for StatusBar<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let separator = sep(self.ascii);

        // ── Brand mark ────────────────────────────────────────────────────────
        let brand = Span::styled(
            " ⬡ sven ",
            Style::default().fg(SE_YELLOW).add_modifier(Modifier::BOLD),
        );

        // ── Busy / spinner ────────────────────────────────────────────────────
        let busy_indicator = if self.agent_busy {
            spinner_char(self.spinner_frame, self.ascii)
        } else {
            " "
        };

        let mode_str = self.mode.to_string();
        // Use cumulative context percentage for the bar display.
        let display_ctx_pct = if self.total_context_tokens > 0 {
            self.total_context_pct
        } else {
            self.context_pct
        };
        let ctx_bar_str = ctx_bar(display_ctx_pct, self.ascii);
        let ctx_pct_str = format!(" {}%", display_ctx_pct);

        // Tool in progress - only shown when a tool is actually running.
        let tool_sym = if self.ascii { "*" } else { "⚙" };
        let tool_span: Span<'static> = if let Some(t) = self.current_tool {
            Span::styled(format!("  {tool_sym} {t}"), Style::default().fg(BAR_TOOL))
        } else {
            Span::raw("")
        };

        // Token counts: "in: 32k out: 1.2k"
        // Use exact provider-reported values.  While the model is generating and
        // the provider hasn't yet sent the output count, fall back to the live
        // streaming approximation (↑Xt). Show cumulative session totals.
        let token_span: Span<'static> = if self.total_context_tokens > 0 {
            let in_str = fmt_tokens(self.total_context_tokens);
            let out_str =
                if self.agent_busy && self.current_tool.is_none() && self.streaming_tokens > 0 {
                    // Exact output count not yet received; show live estimate.
                    format!("↑{}t", self.streaming_tokens)
                } else if self.total_output_tokens > 0 {
                    fmt_tokens(self.total_output_tokens)
                } else {
                    String::new()
                };
            // Cache hit is only relevant for the last turn, not cumulative.
            // Show it only when we have a value from the last turn.
            let cache_str = if self.cache_hit_pct > 0 {
                format!(" cache hit: {}%", self.cache_hit_pct)
            } else {
                String::new()
            };
            let cost_str = if self.total_cost_usd > 0.0 {
                format!(" ${:.4}", self.total_cost_usd)
            } else {
                String::new()
            };
            // Always show "out:" label when we have input tokens, even if 0.
            let out_label = if out_str.is_empty() {
                "0"
            } else {
                out_str.as_str()
            };
            let label = format!("  in: {in_str} out: {out_label}{cache_str}{cost_str}");
            Span::styled(label, Style::default().fg(TEXT_DIM))
        } else {
            Span::raw("")
        };

        // ── Context-sensitive hint (right side), from the key map ──────────────
        let hint = self.hint;

        // ── What the conversation is doing, when it says more than the
        // spinner: something waits for the person, a loop runs, or the
        // connection is lost (the interaction model's summary).
        let summary_span: Span<'static> = match self.summary {
            Some(text) => Span::styled(format!("  {text}"), Style::default().fg(BAR_THINKING)),
            None => Span::raw(""),
        };

        let record_span: Span<'static> = match self.record {
            Some(record) => Span::styled(format!("{record} "), Style::default().fg(TEXT_DIM)),
            None => Span::raw(""),
        };

        let left_spans = vec![
            brand,
            record_span,
            Span::styled(separator, Style::default().fg(BORDER_DIM)),
            Span::styled(
                format!(" {busy_indicator} "),
                Style::default().fg(if self.agent_busy {
                    BAR_THINKING
                } else {
                    TEXT_DIM
                }),
            ),
            Span::styled(self.model_name.to_string(), Style::default().fg(BAR_AGENT)),
            Span::styled(separator, Style::default().fg(BORDER_DIM)),
            Span::styled(format!(" {mode_str} "), mode_style(self.mode)),
            Span::styled(separator, Style::default().fg(BORDER_DIM)),
            Span::styled(" ctx ", Style::default().fg(TEXT_DIM)),
            Span::styled(ctx_bar_str.to_string(), ctx_style(self.context_pct)),
            Span::styled(ctx_pct_str, ctx_style(self.context_pct)),
            token_span,
            if self.summary.is_some() {
                Span::raw("")
            } else {
                tool_span
            },
            summary_span,
        ];

        let right_spans = vec![Span::styled(
            format!("  {hint}  "),
            Style::default().fg(TEXT_DIM),
        )];

        // Render left-aligned left section.
        Paragraph::new(Line::from(left_spans))
            .style(Style::default().bg(BG_ELEVATED))
            .render(area, buf);

        // Render right-aligned right section on top.
        Paragraph::new(Line::from(right_spans))
            .style(Style::default().bg(BG_ELEVATED))
            .alignment(Alignment::Right)
            .render(area, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(record: Option<&str>) -> String {
        let bar = StatusBar {
            model_name: "m",
            mode: AgentMode::Agent,
            context_pct: 0,
            total_context_pct: 0,
            total_context_tokens: 0,
            total_output_tokens: 0,
            total_cost_usd: 0.0,
            cache_hit_pct: 0,
            agent_busy: false,
            current_tool: None,
            ascii: true,
            spinner_frame: 0,
            streaming_tokens: 0,
            summary: None,
            hint: "",
            record,
        };
        let area = Rect::new(0, 0, 80, 1);
        let mut buf = Buffer::empty(area);
        bar.render(area, &mut buf);
        (0..area.width)
            .map(|x| buf[(x, 0)].symbol().to_string())
            .collect()
    }

    /// SEC-3: the person sees from the start whether the session is
    /// recorded on the server or kept on this machine.
    #[test]
    fn the_bar_says_whether_the_session_is_recorded() {
        assert!(rendered(Some("recorded")).contains("sven recorded"));
        assert!(rendered(Some("local")).contains("sven local"));
        assert!(!rendered(None).contains("recorded"));
    }
}
