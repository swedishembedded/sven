// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The chat as the reader sees it: messages, runs of tools folded into one
//! "Ran N tools" row, and tools that expand in place - all within a line
//! budget of one chat pane per item, so expanding something never buries
//! the conversation. This module lays the chat out into lines and answers
//! the actions on its items (expand, collapse, open in the viewer).
//!
//! Swedish Embedded AB implements solutions for keeping autonomous agents'
//! work readable at a glance for its clients. If your team needs expertise
//! in terminal user interfaces for agent runtimes then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::{collections::HashMap, ops::Range};

use ratatui::text::{Line, Span};
use sven_model::{MessageContent, Role};

use crate::{
    app::{
        chat_state::{ChatFocus, ExpandLevel, SegmentId, ViewItem},
        App,
    },
    chat::{
        markdown::{
            apply_role_style, collapsed_preview, segment_bar_style, segment_to_markdown,
            strip_display_anchors,
        },
        segment::{segment_editable_text, tool_runs, ChatSegment, ToolRun},
        tool_lines::{
            fit_to_budget, run_header, tool_detail, tool_full, tool_row, ToolLineCtx, ToolView,
        },
    },
    markdown::{render_markdown, StyledLines},
    ui::inspector::InspectorOverlay,
};
use sven_tool_api::ToolDisplayRegistry;

/// Runs of fewer tools than this are shown as their tools' rows directly:
/// a header saying "Ran 1 tool" would only hide what the tool was.
const MIN_TOOLS_PER_HEADER: usize = 2;

/// A reader's place in the chat: an item, by identity, and how many rows
/// into it the top of the pane is.
struct ReadingAnchor {
    segment: SegmentId,
    run: bool,
    rows_into: isize,
}

/// Width of the indent of a tool inside an expanded run.
const RUN_INDENT: &str = "  ";

enum SegKind {
    Call,
    Result,
    Thinking,
    /// User or agent text: the conversation itself, never cut to a budget.
    Text,
    Other,
}

fn seg_kind(seg: &ChatSegment) -> SegKind {
    match seg {
        ChatSegment::Message(m) => match (&m.role, &m.content) {
            (Role::Assistant, MessageContent::ToolCall { .. }) => SegKind::Call,
            (Role::Tool, MessageContent::ToolResult { .. }) => SegKind::Result,
            (Role::User | Role::Assistant, MessageContent::Text(_)) => SegKind::Text,
            _ => SegKind::Other,
        },
        ChatSegment::Thinking { .. } => SegKind::Thinking,
        _ => SegKind::Other,
    }
}

/// If segment `i` is a tool call answered by the very next segment, that
/// result's index.
fn paired_result(segments: &[ChatSegment], i: usize) -> Option<usize> {
    let call_id = match &segments.get(i)? {
        ChatSegment::Message(m) => match &m.content {
            MessageContent::ToolCall { tool_call_id, .. } => tool_call_id,
            _ => return None,
        },
        _ => return None,
    };
    match segments.get(i + 1)? {
        ChatSegment::Message(m) => match &m.content {
            MessageContent::ToolResult { tool_call_id, .. } if tool_call_id == call_id => {
                Some(i + 1)
            }
            _ => None,
        },
        _ => None,
    }
}

/// The chat being laid out: its lines, each segment's line range and the
/// items the highlight can visit.
struct Layout<'a> {
    lines: StyledLines,
    ranges: Vec<(usize, usize)>,
    items: Vec<ViewItem>,
    /// The chat's segment ids, to tag each item with its segment's.
    ids: &'a [SegmentId],
    /// The cards each tool call's result named, drawn under its row.
    cards: HashMap<String, Vec<sven_interaction::Entity>>,
    /// The boxes of long results, as laid out (TBX-1).
    boxes: Vec<crate::app::chat_state::ResultBox>,
}

impl Layout<'_> {
    /// Segment `i` draws nothing (hidden, or drawn as part of another item).
    fn skip(&mut self, i: usize) {
        let at = self.lines.len();
        self.ranges[i] = (at, at);
    }

    /// Draw `lines` as the item `focus`, which shows segment `i`.
    fn item(&mut self, focus: ChatFocus, i: usize, lines: StyledLines) {
        let start = self.lines.len();
        self.lines.extend(lines);
        let range = (start, self.lines.len());
        self.ranges[i] = range;
        if range.1 > range.0 {
            self.items.push(ViewItem {
                focus,
                lines: range,
                segment: self.ids[focus.index()],
            });
        }
    }
}

fn indented(lines: StyledLines, indent: &'static str) -> StyledLines {
    if indent.is_empty() {
        return lines;
    }
    lines
        .into_iter()
        .map(|line| {
            let mut spans = vec![Span::raw(indent)];
            spans.extend(line.spans);
            Line::from(spans).style(line.style)
        })
        .collect()
}

impl App {
    /// Width the chat is laid out at.
    fn chat_render_width(&self) -> u16 {
        let effective = self.layout.chat_inner_width.max(20);
        match self.tui_config.wrap_width {
            0 => effective,
            w => w.min(effective),
        }
    }

    /// The most lines one item may take inline: one chat pane.
    fn item_line_budget(&self) -> usize {
        usize::from(self.layout.chat_height).max(4)
    }

    fn tool_line_ctx<'a>(
        &'a self,
        displays: Option<&'a ToolDisplayRegistry>,
        agent_tokens: &'a HashMap<String, u64>,
    ) -> ToolLineCtx<'a> {
        ToolLineCtx {
            agent_tokens,
            durations: &self.chat.tool_durations,
            started_at: &self.chat.tool_started_at,
            running: &self.agent.tool_start_times,
            streaming: &self.chat.tool_streaming_content,
            displays,
            width: self.chat_render_width(),
            anim_frame: self.agent.anim_frame,
            ascii: self.ascii(),
            result_rows: usize::from(self.tui_config.chat.result_lines),
            result_offsets: &self.chat.result_offsets,
        }
    }

    /// The tool shown at segment `j` - a call with the result right after
    /// it, or a result whose call is elsewhere - and that result's index.
    fn tool_at(&self, j: usize) -> (Option<ToolView<'_>>, Option<usize>) {
        let segments = self.chat.segments();
        let result = paired_result(segments, j);
        let view = match seg_kind(&segments[j]) {
            SegKind::Call => ToolView::from_segments(
                Some(&segments[j]),
                result.map(|r| &segments[r]),
                &self.chat.tool_args,
            ),
            SegKind::Result => {
                ToolView::from_segments(None, Some(&segments[j]), &self.chat.tool_args)
            }
            _ => None,
        };
        (view, result)
    }

    /// Rebuild `chat.lines`, the segment line ranges and the view items from
    /// the segments plus the streaming tail.
    pub(crate) fn build_display_from_segments(&mut self) {
        let ascii = self.ascii();
        let width = self.chat_render_width();
        let budget = self.item_line_budget();
        let registry = self.shared_tool_displays.get();
        let displays = registry.as_ref().and_then(|r| r.read().ok());
        let agent_tokens = self.agent_tokens_by_call();
        let ctx = self.tool_line_ctx(displays.as_deref(), &agent_tokens);
        let anchor = self.reading_anchor();
        let segments = self.chat.segments();
        let mut out = Layout {
            lines: Vec::new(),
            ranges: vec![(0, 0); segments.len()],
            items: Vec::new(),
            ids: self.chat.segment_ids(),
            cards: self.cards_by_call(),
            boxes: Vec::new(),
        };

        let mut runs = tool_runs(segments, self.tui_config.show_thinking).into_iter();
        let mut next_run = runs.next();
        let mut i = 0;
        while i < segments.len() {
            if let Some(run) = next_run.as_ref().filter(|r| r.segments.start == i) {
                if run.tools >= MIN_TOOLS_PER_HEADER {
                    self.lay_out_run(run, &ctx, budget, &mut out);
                } else {
                    self.lay_out_tools(run.segments.clone(), "", &ctx, budget, &mut out);
                }
                // Messages open with their own blank line; tools do not, so
                // the block closes with one before whatever follows it.
                out.lines.push(Line::default());
                i = run.segments.end;
                next_run = runs.next();
                continue;
            }
            match seg_kind(&segments[i]) {
                SegKind::Thinking if !self.tui_config.show_thinking => out.skip(i),
                // Every tool is in a run; this only keeps the match total.
                SegKind::Call | SegKind::Result => {
                    self.lay_out_tools(i..i + 1, "", &ctx, budget, &mut out)
                }
                kind => {
                    let lines = self.segment_lines(i, width, ascii);
                    let lines = match kind {
                        SegKind::Text => lines,
                        _ => fit_to_budget(lines, budget),
                    };
                    out.item(ChatFocus::Segment(i), i, lines);
                }
            }
            i += 1;
        }
        drop(displays);

        let Layout {
            mut lines,
            ranges,
            items,
            boxes,
            ..
        } = out;
        self.chat.result_boxes = boxes;
        // The box the keys moved in is gone when its tool folded.
        if let Some(call) = &self.chat.in_box {
            if self.chat.result_box(call).is_none() {
                self.chat.in_box = None;
            }
        }
        lines.extend(self.streaming_tail_lines(width, ascii, self.agent.anim_frame));
        self.chat.lines = lines;
        self.chat.segment_line_ranges = ranges;
        self.chat.view_items = items;
        if let Some(anchor) = anchor {
            self.restore_reading_anchor(anchor);
        }
        self.settle_focus();
    }

    /// Where a reader who is not following the output is: the item at the
    /// top of the pane (or the first one below it) and how far into it -
    /// negative when it starts below the top row.
    fn reading_anchor(&self) -> Option<ReadingAnchor> {
        if self.chat.auto_scroll {
            return None;
        }
        let top = self.chat.scroll_offset;
        let item = self.chat.view_items.iter().find(|it| it.lines.1 > top)?;
        Some(ReadingAnchor {
            segment: item.segment,
            run: matches!(item.focus, ChatFocus::ToolRun(_)),
            rows_into: top as isize - item.lines.0 as isize,
        })
    }

    /// Scroll so the anchored item is where it was on the screen, however
    /// much the chat above it grew or shrank.
    fn restore_reading_anchor(&mut self, anchor: ReadingAnchor) {
        let Some(item) = self.chat.view_items.iter().find(|it| {
            it.segment == anchor.segment && matches!(it.focus, ChatFocus::ToolRun(_)) == anchor.run
        }) else {
            return;
        };
        let (start, end) = item.lines;
        // An item that shrank keeps the reader on its last line.
        let rows_into = anchor.rows_into.min(end.saturating_sub(start + 1) as isize);
        let top = (start as isize + rows_into).max(0) as usize;
        self.chat.scroll_offset = top.min(self.max_chat_scroll());
    }

    /// A run of tools: its header and, when expanded, its tools indented
    /// under it.
    fn lay_out_run(&self, run: &ToolRun, ctx: &ToolLineCtx<'_>, budget: usize, out: &mut Layout) {
        let first = run.segments.start;
        let expanded = self.chat.run_expanded(first);
        let tools = self.run_tools(run.segments.clone());
        let at = out.lines.len();
        out.lines.push(run_header(&tools, expanded, ctx));
        out.items.push(ViewItem {
            focus: ChatFocus::ToolRun(first),
            lines: (at, at + 1),
            segment: out.ids[first],
        });
        if expanded {
            self.lay_out_tools(run.segments.clone(), RUN_INDENT, ctx, budget, out);
        } else {
            for j in run.segments.clone() {
                out.skip(j);
            }
        }
    }

    /// The tools in `range`: each call with its result, and results whose
    /// call is not here.
    fn run_tools(&self, range: Range<usize>) -> Vec<ToolView<'_>> {
        let mut tools = Vec::new();
        let mut j = range.start;
        while j < range.end {
            let (view, result) = self.tool_at(j);
            tools.extend(view);
            j = result.unwrap_or(j) + 1;
        }
        tools
    }

    /// Each tool in `range` as an item: its row, or its detail when
    /// expanded (a call's expand state is its own, a lone result's its own).
    fn lay_out_tools(
        &self,
        range: Range<usize>,
        indent: &'static str,
        ctx: &ToolLineCtx<'_>,
        budget: usize,
        out: &mut Layout,
    ) {
        let mut j = range.start;
        while j < range.end {
            let (view, result) = self.tool_at(j);
            match view {
                Some(tool) => {
                    let (mut lines, boxed) = if self.chat.expand_level(j) >= 1 {
                        tool_detail(&tool, ctx, budget)
                    } else {
                        (vec![tool_row(&tool, false, ctx)], None)
                    };
                    if let Some(at) = boxed {
                        let first = out.lines.len() + at.first;
                        out.boxes.push(crate::app::chat_state::ResultBox {
                            call_id: tool.call_id.to_string(),
                            lines: first..first + at.rows,
                            rows: at.rows,
                            total: at.total,
                            offset: at.offset,
                            left: crate::chat::tool_lines::BOX_TEXT_LEFT
                                + u16::try_from(indent.len()).unwrap_or(0),
                            text_width: at.text_width,
                        });
                    }
                    if let Some(cards) = out.cards.get(tool.call_id) {
                        lines.extend(crate::chat::cards::card_lines(cards, ctx.ascii));
                    }
                    out.item(ChatFocus::Segment(j), j, indented(lines, indent));
                }
                None => out.skip(j),
            }
            if let Some(r) = result {
                out.skip(r);
                j = r;
            }
            j += 1;
        }
    }

    /// A message, note or (shown) thinking block, at its expand level.
    fn segment_lines(&self, i: usize, width: u16, ascii: bool) -> StyledLines {
        let seg = &self.chat.segments()[i];
        let expand: ExpandLevel = if self.nvim.disabled {
            self.chat.expand_level(i)
        } else {
            2 // the Neovim buffer always holds everything
        };
        let md = if expand == 0 {
            collapsed_preview(seg, &self.chat.tool_args)
        } else {
            segment_to_markdown(seg, &self.chat.tool_args)
        };
        let lines = render_markdown(&strip_display_anchors(&md), width, ascii);
        let (bar_style, dim) = segment_bar_style(seg);
        apply_role_style(lines, bar_style, dim)
    }

    /// Keep the highlight on something visible: a tool folded into a
    /// collapsed run hands it to the run's header; anything else that is no
    /// longer drawn hands it to whatever is at the middle of the pane.
    fn settle_focus(&mut self) {
        let visible = |f: ChatFocus| self.chat.view_items.iter().any(|it| it.focus == f);
        match self.chat.focus {
            Some(f) if visible(f) => {}
            Some(ChatFocus::Segment(j)) => match self.run_containing(j) {
                Some(start) if visible(ChatFocus::ToolRun(start)) => {
                    self.chat.focus = Some(ChatFocus::ToolRun(start));
                }
                _ => self.recompute_focused_segment(),
            },
            _ => self.recompute_focused_segment(),
        }
    }

    /// The first segment of the run of tools (with a header) holding `j`.
    fn run_containing(&self, j: usize) -> Option<usize> {
        tool_runs(self.chat.segments(), self.tui_config.show_thinking)
            .into_iter()
            .find(|r| r.tools >= MIN_TOOLS_PER_HEADER && r.segments.contains(&j))
            .map(|r| r.segments.start)
    }

    // ── Item actions ──────────────────────────────────────────────────────────

    /// Whether the highlighted item is expanded.
    fn item_expanded(&self, focus: ChatFocus) -> bool {
        match focus {
            ChatFocus::ToolRun(start) => self.chat.run_expanded(start),
            ChatFocus::Segment(i) => match self.chat.segments().get(i) {
                Some(ChatSegment::DelegateSummary { expanded, .. }) => *expanded,
                Some(_) => self.chat.expand_level(i) > 0,
                None => false,
            },
        }
    }

    /// Expand or collapse an item. Text messages expand to their full text;
    /// everything else to at most a pane's worth.
    fn set_item_expanded(&mut self, focus: ChatFocus, expanded: bool) {
        match focus {
            ChatFocus::ToolRun(start) => self.chat.set_run_expanded(start, expanded),
            ChatFocus::Segment(i) => {
                let kind = self.chat.segments().get(i).map(seg_kind);
                if let Some(ChatSegment::DelegateSummary { expanded: e, .. }) =
                    self.chat.segments_mut().get_mut(i)
                {
                    *e = expanded;
                    return;
                }
                let level = match (expanded, kind) {
                    (false, _) => 0,
                    (true, Some(SegKind::Text)) => 2,
                    (true, _) => 1,
                };
                self.chat.set_expand_level(i, level);
            }
        }
    }

    /// Redraw after an item changed size, keeping its first line on screen.
    /// The transcript of a conversation not in use, as a chat pane that
    /// keeps it draws it, `width` columns wide: each message in full and
    /// each tool on its line (SL-SPEC-012 ARC-6, ARC-7: the built-in
    /// transcript, never Neovim's).
    pub(crate) fn transcript_of(
        &self,
        chat: &crate::app::chat_state::ChatState,
        width: u16,
    ) -> StyledLines {
        let ascii = self.ascii();
        let mut out = Vec::new();
        // The tools of a run are lines together; a blank line closes them.
        let mut after_tools = false;
        for seg in chat.segments() {
            if matches!(seg, ChatSegment::Thinking { .. }) && !self.tui_config.show_thinking {
                continue;
            }
            // A tool is its one line; its result is in that line.
            let tool = matches!(seg, ChatSegment::Message(m) if matches!(
                &m.content,
                MessageContent::ToolCall { .. } | MessageContent::ToolResult { .. }
            ));
            if matches!(seg, ChatSegment::Message(m)
                if matches!(&m.content, MessageContent::ToolResult { .. }))
            {
                continue;
            }
            if let ChatSegment::Message(m) = seg {
                if let MessageContent::ToolCall { function, .. } = &m.content {
                    // The tool's name and what it was asked for, on one line.
                    let what = serde_json::from_str::<serde_json::Value>(&function.arguments)
                        .ok()
                        .and_then(|v| {
                            v.as_object()?
                                .values()
                                .find_map(|x| x.as_str().map(str::to_string))
                        })
                        .unwrap_or_default();
                    let what = crate::width_utils::cut_end(
                        &what,
                        usize::from(width).saturating_sub(function.name.len() + 4),
                        ascii,
                    );
                    let mark = if ascii { ">" } else { "▸" };
                    out.push(Line::from(vec![
                        Span::styled(
                            format!("{mark} {} ", function.name),
                            ratatui::style::Style::default().fg(crate::theme::BAR_AGENT),
                        ),
                        Span::styled(
                            what,
                            ratatui::style::Style::default().fg(crate::theme::TEXT_DIM),
                        ),
                    ]));
                    after_tools = true;
                    continue;
                }
            }
            if after_tools {
                out.push(Line::default());
                after_tools = false;
            }
            let md = if tool || crate::app::chat_state::default_expand_level(seg) == 0 {
                collapsed_preview(seg, &chat.tool_args)
            } else {
                segment_to_markdown(seg, &chat.tool_args)
            };
            let lines = render_markdown(&strip_display_anchors(&md), width, ascii);
            let (bar, dim) = segment_bar_style(seg);
            out.extend(apply_role_style(lines, bar, dim));
            if !tool {
                out.push(Line::default());
            }
        }
        out
    }

    /// The tool call the highlight is on, when it is on one (SL-SPEC-012
    /// SEL-1): the selection the chat publishes.
    pub(crate) fn highlighted_call(&self) -> Option<String> {
        let ChatFocus::Segment(i) = self.chat.focus? else {
            return None;
        };
        match self.chat.segments().get(i)? {
            ChatSegment::Message(m) => match &m.content {
                MessageContent::ToolCall { tool_call_id, .. }
                | MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Puts the highlight on the tool call `call_id` and scrolls to it,
    /// opening the run of tools it is folded into (SL-SPEC-012 SEL-3);
    /// false when the chat does not show that call.
    pub(crate) fn show_call(&mut self, call_id: &str) -> bool {
        let Some(at) = self.chat.segments().iter().position(|s| {
            matches!(s, ChatSegment::Message(m) if matches!(
                &m.content,
                MessageContent::ToolCall { tool_call_id, .. } if tool_call_id == call_id
            ))
        }) else {
            return false;
        };
        if let Some(start) = self.run_containing(at) {
            self.chat.set_run_expanded(start, true);
        }
        self.relayout_around(ChatFocus::Segment(at));
        self.scroll_chat_to_show_focus();
        true
    }

    fn relayout_around(&mut self, focus: ChatFocus) {
        self.build_display_from_segments();
        self.ui.search.update_matches(&self.chat.lines);
        self.chat.focus = Some(focus);
        self.settle_focus();
        self.chat.scroll_offset = self.chat.scroll_offset.min(self.max_chat_scroll());
        if let Some((start, _)) = self.focused_item_range() {
            if start < self.chat.scroll_offset {
                self.chat.scroll_offset = start;
            }
        }
    }

    /// The line range of the highlighted item.
    pub(crate) fn focused_item_range(&self) -> Option<(usize, usize)> {
        let focus = self.chat.focus?;
        self.chat
            .view_items
            .iter()
            .find(|it| it.focus == focus)
            .map(|it| it.lines)
    }

    /// The item drawn on line `line`.
    pub(crate) fn item_at_line(&self, line: usize) -> Option<ChatFocus> {
        self.chat
            .view_items
            .iter()
            .find(|it| (it.lines.0..it.lines.1).contains(&line))
            .map(|it| it.focus)
    }

    /// Space, or a click: expand the highlighted item, or collapse it.
    pub(crate) fn toggle_chat_item(&mut self) {
        if let Some(focus) = self.chat.focus {
            let expanded = self.item_expanded(focus);
            self.set_item_expanded(focus, !expanded);
            self.relayout_around(focus);
        }
    }

    /// `l` / Right: expand the item; on an expanded run, step into it.
    pub(crate) fn expand_chat_item(&mut self) {
        let Some(focus) = self.chat.focus else {
            return;
        };
        if !self.item_expanded(focus) {
            self.set_item_expanded(focus, true);
            self.relayout_around(focus);
        } else if let ChatFocus::ToolRun(start) = focus {
            self.chat.focus_segment(start);
            self.settle_focus();
        } else {
            // On an expanded tool with a box: into the box (TBX-3).
            self.enter_result_box();
        }
    }

    /// `h` / Left: collapse the item; on a collapsed tool inside a run,
    /// collapse the run and put the highlight on its header.
    pub(crate) fn collapse_chat_item(&mut self) {
        let Some(focus) = self.chat.focus else {
            return;
        };
        if self.item_expanded(focus) {
            self.set_item_expanded(focus, false);
            self.relayout_around(focus);
        } else if let Some(start) = self.run_containing(focus.index()) {
            if focus != ChatFocus::ToolRun(start) {
                let run = ChatFocus::ToolRun(start);
                self.set_item_expanded(run, false);
                self.relayout_around(run);
            }
        }
    }

    /// Enter: edit the highlighted message if it is one; otherwise expand
    /// or collapse it.
    pub(crate) fn chat_item_is_editable(&self) -> bool {
        matches!(self.chat.focus, Some(ChatFocus::Segment(i))
            if segment_editable_text(self.chat.segments(), i).is_some())
    }

    /// `o`: open everything the highlighted item holds, uncut, in the
    /// full-screen viewer. The chat itself does not move.
    pub(crate) fn open_chat_item(&mut self) {
        let Some(focus) = self.chat.focus else {
            return;
        };
        let registry = self.shared_tool_displays.get();
        let displays = registry.as_ref().and_then(|r| r.read().ok());
        let agent_tokens = self.agent_tokens_by_call();
        let ctx = self.tool_line_ctx(displays.as_deref(), &agent_tokens);
        let (title, lines) = match focus {
            ChatFocus::ToolRun(start) => {
                let end = self.run_end(start).unwrap_or(start + 1);
                let tools = self.run_tools(start..end);
                let mut lines = StyledLines::new();
                for tool in &tools {
                    lines.extend(tool_full(tool, &ctx));
                    lines.push(Line::default());
                }
                (format!("RAN {} TOOLS", tools.len()), lines)
            }
            ChatFocus::Segment(i) => match self.tool_at(i).0 {
                Some(tool) => {
                    let mut lines = tool_full(&tool, &ctx);
                    if let Some(cards) = self.cards_by_call().get(tool.call_id) {
                        lines.extend(crate::chat::cards::card_details(cards));
                    }
                    (tool.name.to_uppercase(), lines)
                }
                None => {
                    let md = segment_to_markdown(&self.chat.segments()[i], &self.chat.tool_args);
                    ("MESSAGE".to_string(), render_markdown(&md, 0, ctx.ascii))
                }
            },
        };
        drop(displays);
        self.open_with(crate::views::viewer::ViewerView::inspector(
            InspectorOverlay::for_content(lines, title),
        ));
    }

    /// The active conversation's cards by the tool call that named them.
    fn cards_by_call(&self) -> HashMap<String, Vec<sven_interaction::Entity>> {
        self.active_snapshot()
            .map(|s| crate::chat::cards::by_call(sven_interaction::entities(s)))
            .unwrap_or_default()
    }

    /// One past the last segment of the run of tools starting at `start`.
    fn run_end(&self, start: usize) -> Option<usize> {
        tool_runs(self.chat.segments(), self.tui_config.show_thinking)
            .into_iter()
            .find(|r| r.segments.start == start)
            .map(|r| r.segments.end)
    }
}
