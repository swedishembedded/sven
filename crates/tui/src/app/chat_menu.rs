// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for reusing what coding agents
// answer, exactly as they wrote it, for its clients. If your team needs
// expertise in terminal interfaces for agent runtimes then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The chat's menu (SL-SPEC-012 MNU-4, MNU-5): on a model turn, the
//! response as markdown and as text, the turn with its tool calls, the turn
//! as ATIF and the turn in the viewer; on a tool call, its arguments and its
//! result; on the person's message, the message and editing it. The text of
//! each copy comes from the conversation's messages, not from the drawn
//! lines, so markdown, code and whitespace are as the model wrote them.

use std::ops::Range;

use sven_model::{MessageContent, Role};

use crate::app::App;
use crate::chat::segment::ChatSegment;
use crate::keys::Action;
use crate::windows::menu::{MenuDoes, MenuEntry};
use crate::windows::view::Effect;

/// The lines of a tool's result the turn with its tool calls keeps, as the
/// result box shows them (TBX-1).
const RESULT_LINES: usize = 12;

/// The text of a segment that is a message of `role` with text.
fn text_of(seg: &ChatSegment, role: Role) -> Option<&str> {
    match seg {
        ChatSegment::Message(m) if m.role == role => match &m.content {
            MessageContent::Text(t) => Some(t),
            _ => None,
        },
        _ => None,
    }
}

/// The segments of the model turn that holds segment `at`: after the
/// person's message before it and before the next one.
fn turn_of(segments: &[ChatSegment], at: usize) -> Range<usize> {
    let person = |s: &ChatSegment| text_of(s, Role::User).is_some();
    let start = segments[..=at.min(segments.len().saturating_sub(1))]
        .iter()
        .rposition(person)
        .map_or(0, |p| p + 1);
    let end = segments[start..]
        .iter()
        .position(person)
        .map_or(segments.len(), |p| start + p);
    start..end
}

/// The response of a turn as the model wrote it: its messages' text,
/// joined by an empty line, with no tool call, result or thinking.
fn response(segments: &[ChatSegment]) -> String {
    segments
        .iter()
        .filter_map(|s| text_of(s, Role::Assistant))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// `markdown` with its marks removed: no `#`, `*`, backticks or fences;
/// list items as lines that begin with `-` (MNU-4).
pub(crate) fn plain_text(markdown: &str) -> String {
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    // How deep in list items: a paragraph in an item ends with the item.
    let mut items = 0usize;
    for event in Parser::new(markdown) {
        match event {
            Event::Text(t) | Event::Code(t) => out.push_str(&t),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::Start(Tag::Item) => {
                items += 1;
                out.push_str("- ");
            }
            Event::End(TagEnd::Item) => {
                items -= 1;
                out.push('\n');
            }
            Event::End(TagEnd::Paragraph) if items > 0 => {}
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock) => {
                out.push_str("\n\n");
            }
            Event::End(TagEnd::List(_)) if items == 0 => out.push('\n'),
            _ => {}
        }
    }
    out.trim_end().to_string()
}

/// The turn as markdown with each tool call as its name, its arguments in
/// a fenced block and its result in another, cut as the box shows it.
fn with_tool_calls(segments: &[ChatSegment]) -> String {
    let mut parts = Vec::new();
    for seg in segments {
        let ChatSegment::Message(m) = seg else {
            continue;
        };
        match &m.content {
            MessageContent::Text(t) if m.role == Role::Assistant => parts.push(t.clone()),
            MessageContent::ToolCall { function, .. } => {
                let arguments = serde_json::from_str::<serde_json::Value>(&function.arguments)
                    .ok()
                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                    .unwrap_or_else(|| function.arguments.clone());
                parts.push(format!(
                    "**{}**\n\n```json\n{arguments}\n```",
                    function.name
                ));
            }
            MessageContent::ToolResult { content, .. } => {
                let text = content.as_text().unwrap_or("(not text)");
                let lines: Vec<&str> = text.lines().collect();
                let mut shown = lines
                    .iter()
                    .take(RESULT_LINES)
                    .copied()
                    .collect::<Vec<_>>()
                    .join("\n");
                if lines.len() > RESULT_LINES {
                    shown.push_str(&format!("\n… {} more lines", lines.len() - RESULT_LINES));
                }
                parts.push(format!("```\n{shown}\n```"));
            }
            _ => {}
        }
    }
    parts.join("\n\n")
}

impl App {
    /// The entries of the chat's menu for its highlighted entry.
    pub(crate) fn chat_menu(&self) -> Vec<MenuEntry> {
        let segments = self.chat.segments();
        let Some(at) = self.chat.focused_segment().filter(|i| *i < segments.len()) else {
            return Vec::new();
        };
        if let Some(text) = text_of(&segments[at], Role::User) {
            return vec![
                MenuEntry::copy("Copy message", text.to_string(), "the message"),
                MenuEntry::action("Edit and send again", Action::EditMessageAtCursor),
            ];
        }
        if let ChatSegment::Message(m) = &segments[at] {
            let call_id = match &m.content {
                MessageContent::ToolCall { tool_call_id, .. }
                | MessageContent::ToolResult { tool_call_id, .. } => Some(tool_call_id),
                _ => None,
            };
            if let Some(call_id) = call_id {
                return self.tool_menu(call_id);
            }
        }
        let turn = turn_of(segments, at);
        let response = response(&segments[turn.clone()]);
        let with_calls = with_tool_calls(&segments[turn.clone()]);
        let atif = self.turn_atif(&segments[..turn.start]);
        vec![
            MenuEntry::copy(
                "Copy response as markdown",
                response.clone(),
                "the response",
            ),
            MenuEntry::copy(
                "Copy response as text",
                plain_text(&response),
                "the response as text",
            ),
            MenuEntry::copy("Copy turn with tool calls", with_calls.clone(), "the turn"),
            MenuEntry::copy("Copy turn as ATIF", atif, "the turn as ATIF"),
            MenuEntry {
                words: "Open in the viewer".into(),
                does: MenuDoes::Effects(vec![Effect::Show {
                    title: "Turn".into(),
                    text: with_calls,
                }]),
            },
        ]
    }

    /// The entries for the tool call `call_id`: its arguments and result.
    fn tool_menu(&self, call_id: &str) -> Vec<MenuEntry> {
        let mut arguments = String::new();
        let mut result = String::new();
        for seg in self.chat.segments() {
            let ChatSegment::Message(m) = seg else {
                continue;
            };
            match &m.content {
                MessageContent::ToolCall {
                    tool_call_id,
                    function,
                } if tool_call_id == call_id => arguments.clone_from(&function.arguments),
                MessageContent::ToolResult {
                    tool_call_id,
                    content,
                } if tool_call_id == call_id => {
                    result = content.as_text().unwrap_or_default().to_string();
                }
                _ => {}
            }
        }
        vec![
            MenuEntry::copy("Copy arguments", arguments, "the arguments"),
            MenuEntry::copy("Copy result", result.clone(), "the result"),
            MenuEntry {
                words: "Open result in the viewer".into(),
                does: MenuDoes::Effects(vec![Effect::Show {
                    title: "Result".into(),
                    text: result,
                }]),
            },
        ]
    }

    /// The steps of the turn after `before` (the segments before it) as
    /// ATIF JSON, taken from the one conversion of the whole conversation,
    /// so it equals the turn in its export (MNU-4).
    fn turn_atif(&self, before: &[ChatSegment]) -> String {
        let people = before
            .iter()
            .filter(|s| text_of(s, Role::User).is_some())
            .count();
        let trajectory = self.active_session_trajectory();
        let mut seen = 0;
        let steps: Vec<&atif::TraceStep> = trajectory
            .steps
            .iter()
            .filter(|s| {
                if s.source == atif::StepOrigin::User {
                    seen += 1;
                    return false;
                }
                seen == people && s.source == atif::StepOrigin::Agent
            })
            .collect();
        serde_json::to_string_pretty(&steps).unwrap_or_default()
    }

    /// The text of the chat's own mouse selection, when it has one.
    pub(crate) fn chat_selection_text(&self) -> Option<String> {
        let (s_line, s_col, e_line, e_col) = self.chat.normalized_selection()?;
        Some(crate::app::chat_ops::extract_selection_text(
            &self.chat.lines,
            &self.chat.result_boxes,
            s_line,
            s_col,
            e_line,
            e_col,
        ))
    }

    /// Puts the chat's highlight on the entry drawn at row `y`, when one is:
    /// a right click asks for the menu of what it is on (MNU-1).
    pub(crate) fn highlight_chat_row(&mut self, y: u16) {
        let pane = self.layout.chat_pane;
        let top = pane.y + 1;
        if y < top || y >= top + pane.height.saturating_sub(2) {
            return;
        }
        let line = usize::from(y - top) + self.chat.scroll_offset;
        if let Some(item) = self.item_at_line(line) {
            self.chat.focus = Some(item);
        }
    }

    /// The cell where the chat's highlighted entry begins on screen, when
    /// it shows.
    pub(crate) fn highlighted_item_cell(&self) -> Option<(u16, u16)> {
        let (start, _) = self.focused_item_range()?;
        let pane = self.layout.chat_pane;
        // The transcript begins under the pane's top rule (`hit_test`).
        let row = start.checked_sub(self.chat.scroll_offset)?;
        let row = u16::try_from(row).ok()?;
        (row < pane.height.saturating_sub(2)).then_some((pane.x + 2, pane.y + 1 + row))
    }
}

#[cfg(test)]
mod tests {
    use super::plain_text;

    /// MNU-4: the response as text has no markdown mark.
    #[test]
    fn plain_text_has_no_markdown_marks() {
        assert_eq!(
            plain_text("# Title\n\nHere is **bold** and `code`:\n\n- one\n- two\n\n```rust\nfn x() {}\n```"),
            "Title\n\nHere is bold and code:\n\n- one\n- two\n\nfn x() {}"
        );
    }
}
