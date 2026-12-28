// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Chat lines for tool activity: a tool's one-line row, its expanded detail
//! (arguments, diff, output) and the header of a run of tools.
//!
//! Every function here is bounded: the detail of a tool stops at the line
//! budget it is given, so a 100 000-line result costs no more to draw than
//! a screenful.
//!
//! Swedish Embedded AB implements solutions for supervising autonomous
//! agents' tool use for its clients. If your team needs expertise in
//! terminal interfaces for agent runtimes then you can procure our services
//! by sending an email to info@swedishembedded.com.

use std::collections::HashMap;
use std::time::Instant;

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use sven_model::MessageContent;
use sven_tool_api::{ToolDisplay, ToolDisplayRegistry};

use crate::{
    chat::{segment::ChatSegment, tool_renderer},
    markdown::StyledLines,
    theme::{tool_scan, BAR_ERROR, TEXT, TEXT_DIM},
    width_utils::{display_width, truncate_to_width},
};

const OK_GREEN: Color = Color::Rgb(80, 200, 120);
const DURATION_GREY: Color = Color::Rgb(120, 120, 140);

/// What the tool lines need from the chat: names, timings, live output and
/// the tools' own display metadata.
pub(crate) struct ToolLineCtx<'a> {
    /// `call_id → seconds` for finished tools.
    pub durations: &'a HashMap<String, f32>,
    /// `call_id → start` for every tool started in this process.
    pub started_at: &'a HashMap<String, Instant>,
    /// `call_id → start` for the tools running right now.
    pub running: &'a HashMap<String, Instant>,
    /// `call_id → output so far` for running tools that stream it.
    pub streaming: &'a HashMap<String, String>,
    /// `call_id → tokens used` for tools that ran a subagent.
    pub agent_tokens: &'a HashMap<String, u64>,
    pub displays: Option<&'a ToolDisplayRegistry>,
    pub width: u16,
    pub anim_frame: u8,
    pub ascii: bool,
    /// The rows of a result box: a longer result is drawn in one (TBX-1).
    pub result_rows: usize,
    /// `call_id → first row shown` of the boxes the person scrolled.
    pub result_offsets: &'a HashMap<String, usize>,
}

/// Where a result box is in the lines of a tool: its first row of text,
/// its rows, the lines of the result and the first one shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BoxAt {
    pub first: usize,
    pub rows: usize,
    pub total: usize,
    pub offset: usize,
    /// The columns of the box's text, which is cut at this width.
    pub text_width: u16,
}

/// The columns of a result box's text in a chat `width` columns wide.
fn box_text_width(width: u16) -> usize {
    usize::from(width).saturating_sub(6).max(8)
}

/// The columns before a result box's text in its rows: the indent, the
/// rule and a space.
pub(crate) const BOX_TEXT_LEFT: u16 = 4;

impl ToolLineCtx<'_> {
    fn display(&self, name: &str) -> Option<&dyn ToolDisplay> {
        self.displays.and_then(|d| d.get(name))
    }
}

/// One tool as the chat shows it: its call and, once it finished, its output.
pub(crate) struct ToolView<'a> {
    pub call_id: &'a str,
    pub name: &'a str,
    pub args: serde_json::Value,
    pub output: Option<String>,
}

/// How a tool stands.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolStatus {
    Running,
    Succeeded,
    Failed,
    /// No result and not running: the turn ended (aborted) before it did.
    Unfinished,
}

impl<'a> ToolView<'a> {
    /// The tool made of a call and/or its result; `None` if neither is a
    /// tool segment.
    pub fn from_segments(
        call: Option<&'a ChatSegment>,
        result: Option<&'a ChatSegment>,
        tool_names: &'a HashMap<String, String>,
    ) -> Option<Self> {
        let output = result.and_then(|seg| match seg {
            ChatSegment::Message(m) => match &m.content {
                MessageContent::ToolResult {
                    tool_call_id,
                    content,
                } => Some((tool_call_id.as_str(), content.to_string())),
                _ => None,
            },
            _ => None,
        });
        let called = call.and_then(|seg| match seg {
            ChatSegment::Message(m) => match &m.content {
                MessageContent::ToolCall {
                    tool_call_id,
                    function,
                } => Some((tool_call_id.as_str(), function)),
                _ => None,
            },
            _ => None,
        });
        match (called, output) {
            (Some((call_id, function)), output) => Some(Self {
                call_id,
                name: function.name.as_str(),
                args: serde_json::from_str(&function.arguments).unwrap_or(serde_json::Value::Null),
                output: output.map(|(_, text)| text),
            }),
            (None, Some((call_id, text))) => Some(Self {
                call_id,
                name: tool_names.get(call_id).map_or("tool", String::as_str),
                args: serde_json::Value::Null,
                output: Some(text),
            }),
            (None, None) => None,
        }
    }

    pub fn status(&self, ctx: &ToolLineCtx<'_>) -> ToolStatus {
        match &self.output {
            Some(out) if out.starts_with("error:") => ToolStatus::Failed,
            Some(_) => ToolStatus::Succeeded,
            None if ctx.running.contains_key(self.call_id) => ToolStatus::Running,
            None => ToolStatus::Unfinished,
        }
    }

    /// Seconds the tool ran, or has been running.
    pub fn seconds(&self, ctx: &ToolLineCtx<'_>) -> Option<f32> {
        ctx.durations.get(self.call_id).copied().or_else(|| {
            ctx.running
                .get(self.call_id)
                .map(|start| start.elapsed().as_secs_f32())
        })
    }

    /// When the tool started and when it ended (now, while running).
    fn span(&self, ctx: &ToolLineCtx<'_>) -> Option<(Instant, Instant)> {
        let start = *ctx.started_at.get(self.call_id)?;
        let end = match ctx.durations.get(self.call_id) {
            Some(secs) => start + std::time::Duration::from_secs_f32(*secs),
            None => Instant::now(),
        };
        Some((start, end))
    }
}

/// `950`, `12.3k`, `1.2M`.
pub(crate) fn format_tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.1}M", n as f64 / 1_000_000.0),
    }
}

/// A duration in its one form, in every view (SL-SPEC-012 VQ-3): `850ms`,
/// `12.4s`, `3m 05s`, `1h 12m`.
pub(crate) fn format_duration(secs: f32) -> String {
    let whole = secs as u64;
    match whole {
        _ if secs < 1.0 => format!("{}ms", (secs * 1000.0).round() as u64),
        1..=59 => format!("{secs:.1}s"),
        60..=3599 => format!("{}m {:02}s", whole / 60, whole % 60),
        _ => format!("{}h {:02}m", whole / 3600, (whole % 3600) / 60),
    }
}

fn marker(expanded: bool, ascii: bool) -> &'static str {
    match (expanded, ascii) {
        (true, false) => "▾",
        (false, false) => "▸",
        (true, true) => "v",
        (false, true) => ">",
    }
}

fn status_spans(
    status: ToolStatus,
    seconds: Option<f32>,
    ctx: &ToolLineCtx<'_>,
) -> Vec<Span<'static>> {
    let (sym, color) = match status {
        ToolStatus::Running => (tool_scan(ctx.anim_frame, ctx.ascii), TEXT_DIM),
        ToolStatus::Succeeded => (if ctx.ascii { "ok" } else { "✓" }, OK_GREEN),
        ToolStatus::Failed => (if ctx.ascii { "x" } else { "✗" }, BAR_ERROR),
        ToolStatus::Unfinished => ("-", TEXT_DIM),
    };
    let mut spans = vec![Span::styled(format!("  {sym}"), Style::default().fg(color))];
    if let Some(secs) = seconds {
        spans.push(Span::styled(
            format!("  {}", format_duration(secs)),
            Style::default().fg(DURATION_GREY),
        ));
    }
    spans
}

/// The one-line row of a tool: icon, name, what it worked on, its status
/// and how long it took.
pub(crate) fn tool_row(
    tool: &ToolView<'_>,
    expanded: bool,
    ctx: &ToolLineCtx<'_>,
) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!("{} ", marker(expanded, ctx.ascii)),
        Style::default().fg(TEXT_DIM),
    )];
    spans.extend(tool_renderer::render_tool_call_collapsed(
        tool.name,
        &tool.args,
        None,
        ctx.display(tool.name),
        usize::from(ctx.width).saturating_sub(16),
    ));
    spans.extend(status_spans(tool.status(ctx), tool.seconds(ctx), ctx));
    if let Some(tokens) = ctx.agent_tokens.get(tool.call_id).filter(|t| **t > 0) {
        spans.push(Span::styled(
            format!(" · {} tok", format_tokens(*tokens)),
            Style::default().fg(DURATION_GREY),
        ));
    }
    Line::from(spans)
}

/// The footer of a view cut short at its line budget.
pub(crate) fn more_lines_footer(hidden: usize) -> Line<'static> {
    Line::from(Span::styled(
        format!("  … {hidden} more lines · o: open in viewer"),
        Style::default().fg(TEXT_DIM).add_modifier(Modifier::ITALIC),
    ))
}

/// Cut `lines` down to `max_lines`, the last of them a footer saying how
/// many were left out. Views that fit are returned unchanged.
pub(crate) fn fit_to_budget(mut lines: StyledLines, max_lines: usize) -> StyledLines {
    let max_lines = max_lines.max(2);
    if lines.len() > max_lines {
        let hidden = lines.len() - (max_lines - 1);
        lines.truncate(max_lines - 1);
        lines.push(more_lines_footer(hidden));
    }
    lines
}

fn output_line(text: &str, width: u16) -> Line<'static> {
    Line::from(Span::styled(
        format!(
            "    {}",
            truncate_to_width(text, usize::from(width).saturating_sub(4))
        ),
        Style::default().fg(TEXT),
    ))
}

/// `n` with a comma between each three digits: `1,240`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A result of more lines than the box has rows (TBX-1, TBX-5): a top rule
/// with the count, `rows` rows of the result from `offset`, each with the
/// scrollbar's cell at its right, and a bottom rule. The scrollbar has an
/// ASCII form and is outside the result's text.
pub(crate) fn result_box(
    output: &[&str],
    offset: usize,
    rows: usize,
    width: u16,
    ascii: bool,
) -> StyledLines {
    let dim = Style::default().fg(TEXT_DIM);
    let total = output.len();
    let inner = box_text_width(width);
    let (h, v, tl, tr, bl, br, thumb) = if ascii {
        ("-", "|", "+", "+", "+", "+", "#")
    } else {
        ("─", "│", "┌", "┐", "└", "┘", "█")
    };
    let title = format!(" result · {} lines ", thousands(total));
    // The rules are as wide as a row: indent, rule, space, text, bar.
    let fill = inner.saturating_sub(display_width(&title));
    let mut lines = vec![Line::from(Span::styled(
        format!("  {tl}{h}{title}{}{tr}", h.repeat(fill)),
        dim,
    ))];
    let size = (rows * rows / total.max(1)).clamp(1, rows);
    let travel = total.saturating_sub(rows).max(1);
    let at = offset.min(travel) * (rows - size) / travel;
    for row in 0..rows {
        let text = output.get(offset + row).copied().unwrap_or("");
        let cut = truncate_to_width(text, inner);
        let pad = " ".repeat(inner.saturating_sub(display_width(&cut)));
        let bar = if (at..at + size).contains(&row) {
            thumb
        } else {
            v
        };
        lines.push(Line::from(vec![
            Span::styled(format!("  {v} "), dim),
            Span::styled(format!("{cut}{pad}"), Style::default().fg(TEXT)),
            Span::styled(bar.to_string(), dim),
        ]));
    }
    lines.push(Line::from(Span::styled(
        format!("  {bl}{}{br}", h.repeat(inner + 1)),
        dim,
    )));
    lines
}

/// A tool expanded: its row, what it was asked to do (the command, the
/// path, an edit's diff) and its output, in at most `max_lines` lines.
/// While it runs, the output is the tail of what it has streamed so far.
/// An output longer than a result box is drawn in one instead, whose place
/// is returned (TBX-1).
pub(crate) fn tool_detail(
    tool: &ToolView<'_>,
    ctx: &ToolLineCtx<'_>,
    max_lines: usize,
) -> (StyledLines, Option<BoxAt>) {
    let mut lines = vec![tool_row(tool, true, ctx)];
    if !tool.args.is_null() {
        lines.extend(
            tool_renderer::render_tool_call_expanded(
                tool.name,
                &tool.args,
                ctx.width.saturating_sub(2),
                ctx.display(tool.name),
            )
            .into_iter()
            .map(|line| {
                let mut spans = vec![Span::raw("  ")];
                spans.extend(line.spans);
                Line::from(spans)
            }),
        );
    }
    let max_lines = max_lines.max(2);
    let streamed = ctx.streaming.get(tool.call_id);
    let whole: Vec<&str> = match (&tool.output, streamed) {
        (Some(out), _) => out.lines().collect(),
        (None, Some(live)) => live.lines().collect(),
        (None, None) => Vec::new(),
    };
    if ctx.result_rows > 0 && whole.len() > ctx.result_rows {
        // A running tool's box follows its end until the person scrolls
        // it (TBX-4); a finished one shows its top.
        let last = whole.len() - ctx.result_rows;
        let offset = match ctx.result_offsets.get(tool.call_id) {
            Some(o) => (*o).min(last),
            None if tool.output.is_none() => last,
            None => 0,
        };
        let first = lines.len() + 1;
        lines.extend(result_box(
            &whole,
            offset,
            ctx.result_rows,
            ctx.width,
            ctx.ascii,
        ));
        let at = BoxAt {
            first,
            rows: ctx.result_rows,
            total: whole.len(),
            offset,
            text_width: u16::try_from(box_text_width(ctx.width)).unwrap_or(u16::MAX),
        };
        return (lines, Some(at));
    }
    let output: Vec<&str> = match (&tool.output, streamed) {
        (Some(out), _) => out.lines().collect(),
        (None, Some(live)) => {
            // While it runs, the newest output is what matters.
            let live: Vec<&str> = live.lines().collect();
            let room = max_lines.saturating_sub(lines.len());
            live[live.len().saturating_sub(room)..].to_vec()
        }
        (None, None) => Vec::new(),
    };
    let total = lines.len() + output.len();
    if total <= max_lines {
        lines.extend(output.iter().map(|l| output_line(l, ctx.width)));
        return (lines, None);
    }
    // Over budget: keep what fits, then one line saying how much is left.
    let keep = max_lines - 1;
    lines.truncate(keep);
    let room = keep - lines.len();
    lines.extend(output.iter().take(room).map(|l| output_line(l, ctx.width)));
    lines.push(more_lines_footer(total - keep));
    (lines, None)
}

/// Everything about a tool, uncut, for the full-screen viewer.
pub(crate) fn tool_full(tool: &ToolView<'_>, ctx: &ToolLineCtx<'_>) -> StyledLines {
    let mut lines = vec![tool_row(tool, true, ctx)];
    if !tool.args.is_null() {
        lines.extend(tool_renderer::render_tool_call_expanded(
            tool.name,
            &tool.args,
            ctx.width,
            ctx.display(tool.name),
        ));
    }
    let output = tool
        .output
        .as_deref()
        .or(ctx.streaming.get(tool.call_id).map(String::as_str))
        .unwrap_or("");
    lines.extend(output.lines().map(|l| Line::from(l.to_string())));
    lines
}

/// The header of a run of tools: `▸ Ran 4 tools · 1 failed · 3.2s`, or
/// `Running …` with the tool that is running now while any still is.
pub(crate) fn run_header(
    tools: &[ToolView<'_>],
    expanded: bool,
    ctx: &ToolLineCtx<'_>,
) -> Line<'static> {
    let statuses: Vec<ToolStatus> = tools.iter().map(|t| t.status(ctx)).collect();
    let running = tools
        .iter()
        .zip(&statuses)
        .find(|(_, s)| **s == ToolStatus::Running)
        .map(|(t, _)| t);
    let failed = statuses
        .iter()
        .filter(|s| **s == ToolStatus::Failed)
        .count();
    let n = tools.len();
    let noun = if n == 1 { "tool" } else { "tools" };
    let verb = if running.is_some() { "Running" } else { "Ran" };

    let mut spans = vec![
        Span::styled(
            format!("{} ", marker(expanded, ctx.ascii)),
            Style::default().fg(TEXT_DIM),
        ),
        Span::styled(
            format!("{verb} {n} {noun}"),
            Style::default().fg(TEXT).add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(tool) = running {
        spans.push(Span::styled(
            format!(" · {} {}", tool.name, tool_scan(ctx.anim_frame, ctx.ascii)),
            Style::default().fg(TEXT_DIM),
        ));
    }
    if failed > 0 {
        spans.push(Span::styled(
            format!(" · {failed} failed"),
            Style::default().fg(BAR_ERROR),
        ));
    }
    // Wall-clock time from the first start to the last end: tools in a
    // batch run in parallel, so their durations do not add up.
    let spans_known: Vec<_> = tools.iter().filter_map(|t| t.span(ctx)).collect();
    if spans_known.len() == n {
        let start = spans_known.iter().map(|s| s.0).min();
        let end = spans_known.iter().map(|s| s.1).max();
        if let (Some(start), Some(end)) = (start, end) {
            spans.push(Span::styled(
                format!(" · {}", format_duration((end - start).as_secs_f32())),
                Style::default().fg(DURATION_GREY),
            ));
        }
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_counts_read_at_a_glance() {
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(12_300), "12.3k");
        assert_eq!(format_tokens(1_250_000), "1.2M");
    }

    #[test]
    fn durations_read_at_a_glance() {
        assert_eq!(format_duration(0.42), "420ms");
        assert_eq!(format_duration(12.7), "12.7s");
        assert_eq!(format_duration(185.0), "3m 05s");
        assert_eq!(format_duration(3720.0), "1h 02m");
    }

    #[test]
    fn a_view_over_budget_ends_in_a_footer_counting_what_it_left_out() {
        let lines: StyledLines = (0..50).map(|i| Line::from(format!("{i}"))).collect();
        let fitted = fit_to_budget(lines, 10);
        assert_eq!(fitted.len(), 10);
        assert!(fitted[9].to_string().contains("41 more lines"));
    }
}
