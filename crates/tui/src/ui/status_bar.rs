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
    /// The keys of the pane in focus, from the key map, joined by ` · `.
    pub hint: &'a str,
    /// The key to the next pane, when the tab has more than one (STA-6).
    pub window_hint: Option<&'a str>,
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

        // ── The segments, by class (SL-SPEC-012 STA-4) ────────────────────
        use super::status_fit::{fit, place, Segment, Side};
        let dim = |text: String| Span::styled(text, Style::default().fg(TEXT_DIM));
        let rule = || Span::styled(separator, Style::default().fg(BORDER_DIM));
        let busy = Span::styled(
            format!(" {busy_indicator} "),
            Style::default().fg(if self.agent_busy {
                BAR_THINKING
            } else {
                TEXT_DIM
            }),
        );
        let model = self.model_name.to_string();
        let short_model = model.rsplit('/').next().unwrap_or(&model).to_string();
        let mut segments = vec![
            Segment {
                class: 8,
                side: Side::Left,
                full: vec![brand.clone(), record_span],
                short: None,
                ruled: false,
            },
            Segment {
                class: 2,
                side: Side::Left,
                full: vec![busy],
                short: None,
                ruled: true,
            },
            Segment {
                class: 5,
                side: Side::Left,
                full: vec![Span::styled(model, Style::default().fg(BAR_AGENT))],
                short: Some(vec![Span::styled(
                    short_model,
                    Style::default().fg(BAR_AGENT),
                )]),
                ruled: false,
            },
            Segment {
                class: 2,
                side: Side::Left,
                full: vec![Span::styled(format!(" {mode_str} "), mode_style(self.mode))],
                short: None,
                ruled: true,
            },
            Segment {
                class: 6,
                side: Side::Left,
                full: vec![
                    dim(" ctx ".into()),
                    Span::styled(ctx_bar_str.to_string(), ctx_style(self.context_pct)),
                    Span::styled(ctx_pct_str.clone(), ctx_style(self.context_pct)),
                ],
                short: Some(vec![Span::styled(ctx_pct_str, ctx_style(self.context_pct))]),
                ruled: true,
            },
            Segment {
                class: 8,
                side: Side::Left,
                full: vec![token_span],
                short: None,
                ruled: false,
            },
        ];
        if self.summary.is_none() {
            segments.push(Segment {
                class: 2,
                side: Side::Left,
                full: vec![tool_span],
                short: None,
                ruled: false,
            });
        }
        segments.push(Segment {
            class: 1,
            side: Side::Left,
            full: vec![summary_span],
            short: None,
            ruled: false,
        });
        // The keys: the next pane's first when the tab has more than one
        // (STA-6), then the view's first, then the rest (STA-1).
        let mut keys = hint.split(" · ").filter(|k| !k.is_empty());
        if let Some(window) = self.window_hint {
            segments.push(Segment {
                class: 3,
                side: Side::Right,
                full: vec![dim(format!("{window} · "))],
                short: None,
                ruled: false,
            });
        }
        if let Some(first) = keys.next() {
            let key_only = first.split(' ').next().unwrap_or(first).to_string();
            segments.push(Segment {
                class: 4,
                side: Side::Right,
                full: vec![dim(first.to_string())],
                short: Some(vec![dim(key_only)]),
                ruled: false,
            });
        }
        for key in keys {
            segments.push(Segment {
                class: 7,
                side: Side::Right,
                full: vec![dim(format!(" · {key}"))],
                short: None,
                ruled: false,
            });
        }
        let columns = usize::from(area.width);
        let forms = fit(columns.saturating_sub(1), &segments);
        let (left, right) = place(
            columns.saturating_sub(1),
            &segments,
            &forms,
            &rule(),
            self.ascii,
        );

        Paragraph::new(Line::from(left))
            .style(Style::default().bg(BG_ELEVATED))
            .render(area, buf);
        let mut right = right;
        right.push(Span::raw(" "));
        Paragraph::new(Line::from(right))
            .style(Style::default().bg(BG_ELEVATED))
            .alignment(Alignment::Right)
            .render(area, buf);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rendered(record: Option<&str>) -> String {
        rendered_with(record, None, "", None)
    }

    fn rendered_with(
        record: Option<&str>,
        summary: Option<&str>,
        hint: &str,
        window_hint: Option<&str>,
    ) -> String {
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
            summary,
            hint,
            window_hint,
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

    /// SL-SPEC-012 STA-7, F-24: at 80 columns, with the work view's keys,
    /// what waits for the person is shown whole and no part of the row is
    /// drawn over another.
    #[test]
    fn what_waits_is_whole_and_the_keys_give_way() {
        let row = rendered_with(
            Some("recorded"),
            Some("Waiting for your review"),
            "s steer · x stop · g goal · <Esc> close",
            Some("C-w w next pane"),
        );
        assert!(row.contains("Waiting for your review"), "{row}");
        assert!(
            row.contains("s steer") || row.contains("C-w w"),
            "a key still shows: {row}"
        );
        assert!(
            !row.contains("<Esc> close"),
            "the last keys gave way: {row}"
        );
    }
}
