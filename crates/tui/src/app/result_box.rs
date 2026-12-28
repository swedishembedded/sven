// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for reading what coding agents
// run, for its clients. If your team needs expertise in terminal
// interfaces for agent runtimes then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Boxes of long tool results in the chat (SL-SPEC-012 section 14.6): the
//! wheel over a box scrolls it and, at its end, the transcript; the keys of
//! the `result` scope move in the box, copy the whole result and leave it.

use crate::app::App;
use crate::chat::segment::ChatSegment;
use crate::keys::Action;

/// Lines a notch of the wheel scrolls a box.
const WHEEL_LINES: isize = 3;

impl App {
    /// The wheel over the box on line `abs_line`: the box scrolls; at its
    /// end the transcript does (TBX-2).
    pub(crate) fn result_wheel(&mut self, abs_line: usize, down: bool) {
        let Some(call) = self.chat.result_box_at(abs_line).map(|b| b.call_id.clone()) else {
            return;
        };
        let delta = if down { WHEEL_LINES } else { -WHEEL_LINES };
        if self.chat.scroll_result(&call, delta) {
            self.build_display_from_segments();
        } else if down {
            self.scroll_down(1);
        } else {
            self.scroll_up(1);
        }
    }

    /// Enters the box of the highlighted tool's result, when it has one
    /// (TBX-3); whether it did.
    pub(crate) fn enter_result_box(&mut self) -> bool {
        let Some(call) = self.highlighted_call() else {
            return false;
        };
        if self.chat.result_box(&call).is_none() {
            return false;
        }
        self.chat.in_box = Some(call);
        true
    }

    /// A key of the `result` scope (TBX-3).
    pub(crate) fn result_key(&mut self, action: &Action) {
        let Some(call) = self.chat.in_box.clone() else {
            return;
        };
        let Some(b) = self.chat.result_box(&call).cloned() else {
            self.chat.in_box = None;
            return;
        };
        let half = isize::try_from(b.rows / 2).unwrap_or(1).max(1);
        let total = isize::try_from(b.total).unwrap_or(isize::MAX);
        let delta = match action {
            Action::ResultDown => 1,
            Action::ResultUp => -1,
            Action::ResultHalfDown => half,
            Action::ResultHalfUp => -half,
            Action::ResultTop => -total,
            Action::ResultBottom => total,
            Action::ResultLeave => {
                self.chat.in_box = None;
                return;
            }
            Action::ResultCopy => {
                let text = self.result_text(&call);
                self.copy_text(&text, "the result");
                return;
            }
            _ => return,
        };
        if self.chat.scroll_result(&call, delta) {
            self.build_display_from_segments();
        }
    }

    /// The whole result of the tool call `call`, as the tool gave it.
    pub(crate) fn result_text(&self, call: &str) -> String {
        self.chat
            .segments()
            .iter()
            .find_map(|s| match s {
                ChatSegment::Message(m) => match &m.content {
                    sven_model::MessageContent::ToolResult {
                        tool_call_id,
                        content,
                    } if tool_call_id == call => content.as_text().map(str::to_string),
                    _ => None,
                },
                _ => None,
            })
            .or_else(|| self.chat.tool_streaming_content.get(call).cloned())
            .unwrap_or_default()
    }
}
