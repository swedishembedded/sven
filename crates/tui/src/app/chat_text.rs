// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for selecting and copying what
// coding agents wrote and ran, for its clients. If your team needs
// expertise in terminal interfaces for agent runtimes then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The chat's text as text areas of the window system (SL-SPEC-012 TXT-1 to
//! TXT-3): the transcript, the input box and each box of a long tool
//! result. Area 0 is the transcript, area 1 the input box, area `2 + i` the
//! `i`-th box of the transcript; a box that is not on screen keeps its
//! index with no rows, so a selection in it stays its own. A box is a hole
//! in the transcript: its rules and rows belong to the box alone.

use ratatui::layout::Rect;

use crate::app::App;
use crate::ui::chat_pane::ChatPane;
use crate::windows::selection::{At, TextArea};

/// The index of the transcript's text area.
const TRANSCRIPT: usize = 0;
/// The index of the input box's text area.
const INPUT: usize = 1;
/// The index of the first box's text area.
const FIRST_BOX: usize = 2;

impl App {
    /// The text areas of the chat drawn into `area` (below the pane's title
    /// row). None while Neovim draws the transcript: it keeps its own
    /// selection (SLC-8).
    pub(crate) fn chat_text_areas(&self, area: Rect) -> Vec<TextArea> {
        if !self.nvim.disabled {
            return Vec::new();
        }
        let pane = Rect {
            y: area.y.saturating_sub(1),
            height: area.height + 1,
            ..area
        };
        let layout = self.chat_layout_in(pane);
        let shown = ChatPane::transcript_area(
            layout.chat_pane,
            self.chat.lines.len(),
            self.chat.scroll_offset,
            !self.chat.auto_scroll && !self.chat.lines.is_empty(),
        );
        let welcome = self.chat.segments().is_empty()
            && self.chat.streaming_buffer.is_empty()
            && !self.agent.busy;
        let transcript_rect = if welcome {
            Rect { height: 0, ..shown }
        } else {
            shown
        };
        let lines: Vec<String> = self
            .chat
            .lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        let wrapped = self
            .chat
            .lines
            .iter()
            .map(crate::markdown::goes_on)
            .collect();
        let holes = self
            .chat
            .result_boxes
            .iter()
            .map(|b| {
                // The title rule above the box's rows and the bottom rule.
                b.lines.start.saturating_sub(1)..(b.lines.end + 1).min(lines.len())
            })
            .collect();
        let mut areas = vec![TextArea {
            rect: transcript_rect,
            lines,
            wrapped,
            first: self.chat.scroll_offset,
            indent: 0,
            margins: Vec::new(),
            holes,
        }];
        areas.push(self.input_text_area(&layout));
        for b in &self.chat.result_boxes {
            areas.push(self.box_text_area(b, shown));
        }
        areas
    }

    /// The input box's text: the buffer being edited, wrapped as drawn.
    fn input_text_area(&self, layout: &crate::layout::AppLayout) -> TextArea {
        let (content, cursor, scroll) =
            if self.edit.queue_index.is_some() || self.edit.message_index.is_some() {
                (&self.edit.buffer, self.edit.cursor, self.edit.scroll_offset)
            } else {
                (
                    &self.input.buffer,
                    self.input.cursor,
                    self.input.scroll_offset,
                )
            };
        let inner = crate::theme::open_pane_block("", false, false).inner(layout.input_pane);
        let rows_above = self.input.attachments.len() + usize::from(self.voice_status().is_some());
        match crate::ui::input_pane::input_text(inner, rows_above, content, cursor, scroll) {
            Some(text) => TextArea {
                rect: text.rect,
                lines: text.wrap.lines,
                wrapped: text.wrap.soft,
                first: text.scroll,
                indent: 0,
                margins: Vec::new(),
                holes: Vec::new(),
            },
            None => TextArea {
                rect: Rect::default(),
                lines: Vec::new(),
                wrapped: Vec::new(),
                first: 0,
                indent: 0,
                margins: Vec::new(),
                holes: Vec::new(),
            },
        }
    }

    /// The text of a result box: the whole result, the rows of it that the
    /// transcript shows put at their place on the screen.
    fn box_text_area(&self, b: &crate::app::chat_state::ResultBox, shown: Rect) -> TextArea {
        let top = self.chat.scroll_offset;
        let rows = top..top + usize::from(shown.height);
        let from = b.lines.start.max(rows.start);
        let to = b.lines.end.min(rows.end).max(from);
        let left = shown.x + b.left;
        let width = b.text_width.min(shown.width.saturating_sub(b.left));
        TextArea {
            rect: Rect::new(
                left,
                shown.y + u16::try_from(from - top).unwrap_or(0),
                width,
                u16::try_from(to - from).unwrap_or(0),
            ),
            wrapped: Vec::new(),
            lines: self
                .result_text(&b.call_id)
                .lines()
                .map(str::to_string)
                .collect(),
            first: b.offset + (from - b.lines.start),
            indent: 0,
            margins: Vec::new(),
            holes: Vec::new(),
        }
    }

    /// Where a selection by keys starts in the chat: in the box the keys of
    /// the `result` scope are in, at its first shown line; else at the
    /// highlighted entry's first line, or the transcript's first shown one.
    pub(crate) fn chat_text_cursor(&self) -> (usize, At) {
        if let Some(call) = &self.chat.in_box {
            if let Some(i) = self
                .chat
                .result_boxes
                .iter()
                .position(|b| b.call_id == *call)
            {
                let line = self.chat.result_boxes[i].offset;
                return (FIRST_BOX + i, At { line, column: 0 });
            }
        }
        let top = self.chat.scroll_offset;
        let line = self
            .focused_item_range()
            .map(|r| r.0)
            .filter(|l| *l >= top && *l < top + usize::from(self.layout.chat_height))
            .unwrap_or(top);
        (TRANSCRIPT, At { line, column: 0 })
    }

    /// Scrolls the chat's text area `index` by `lines` (down when positive)
    /// for a selection held at its edge (SLC-2).
    pub(crate) fn scroll_chat_text(&mut self, index: usize, lines: i32) {
        match index {
            TRANSCRIPT => {
                let n = u16::try_from(lines.unsigned_abs()).unwrap_or(u16::MAX);
                if lines < 0 {
                    self.scroll_up(n);
                } else {
                    self.scroll_down(n);
                }
            }
            INPUT => {
                let scroll = if self.edit.queue_index.is_some() || self.edit.message_index.is_some()
                {
                    &mut self.edit.scroll_offset
                } else {
                    &mut self.input.scroll_offset
                };
                *scroll = scroll.saturating_add_signed(lines as isize);
            }
            _ => {
                let Some(call) = self
                    .chat
                    .result_boxes
                    .get(index - FIRST_BOX)
                    .map(|b| b.call_id.clone())
                else {
                    return;
                };
                if self.chat.scroll_result(&call, lines as isize) {
                    self.build_display_from_segments();
                }
            }
        }
    }
}
