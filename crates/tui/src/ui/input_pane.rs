// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Input pane widget - Claude-style open layout with `>` prompt indicator,
//! top/bottom HR lines only (no left/right borders for clean copy-paste),
//! attachment bullet lines, character counter, and optional vertical scrollbar.

use std::path::PathBuf;

use ratatui::{
    buffer::Buffer,
    layout::{Alignment, Rect},
    prelude::StatefulWidget,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph, ScrollbarState, Widget},
};

use crate::input_wrap::{wrap_content, WrapState};

use super::sven_scrollbar;
use crate::theme::{open_pane_block, open_pane_block_resizing, BAR_AGENT, BG, TEXT_DIM};

// ── InputAttachment ───────────────────────────────────────────────────────────

/// What an attachment is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentKind {
    /// An image file the person pasted the path of.
    Image,
    /// Text too long to send as the message's own ([`MAX_MESSAGE_BYTES`](sven_vocab::message::MAX_MESSAGE_BYTES)),
    /// kept in a file of its own: its size in bytes.
    Text { bytes: usize },
    /// An item of the service the person is signed in to (SL-SPEC-012
    /// ATT-4): its reference (`entity:<id>`, `conversation:<id>`, ...). Its
    /// content is read when the message is sent (ATT-5).
    Reference { reference: String },
    /// A reference whose content was read for the message, kept at the path:
    /// the message names the reference and the file, never the content.
    Fetched { reference: String, bytes: usize },
}

/// What goes with the current message: an image pasted by path, text too
/// long for the message itself, or an item of the service. The agent
/// receives the path, or the reference and the path its content was read to.
#[derive(Debug, Clone)]
pub struct InputAttachment {
    pub path: PathBuf,
    pub kind: AttachmentKind,
    /// What the pill shows for an item of the service: its title.
    pub title: Option<String>,
}

impl InputAttachment {
    /// An image file.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            kind: AttachmentKind::Image,
            title: None,
        }
    }

    /// Text of `bytes` bytes, kept at `path`.
    pub fn text(path: PathBuf, bytes: usize) -> Self {
        Self {
            path,
            kind: AttachmentKind::Text { bytes },
            title: None,
        }
    }

    /// An item of the service, titled `title`, by its reference.
    pub fn reference(title: impl Into<String>, reference: impl Into<String>) -> Self {
        Self {
            path: PathBuf::new(),
            kind: AttachmentKind::Reference {
                reference: reference.into(),
            },
            title: Some(title.into()),
        }
    }

    /// The reference of an item of the service, read or not.
    pub fn service_reference(&self) -> Option<&str> {
        match &self.kind {
            AttachmentKind::Reference { reference } | AttachmentKind::Fetched { reference, .. } => {
                Some(reference)
            }
            _ => None,
        }
    }

    /// This item of the service, its content of `bytes` bytes kept at `path`.
    #[must_use]
    pub fn fetched(self, path: PathBuf, bytes: usize) -> Self {
        let reference = self.service_reference().unwrap_or_default().to_string();
        Self {
            path,
            kind: AttachmentKind::Fetched { reference, bytes },
            title: self.title,
        }
    }

    /// Short display name: the item's title, or the file name.
    pub fn display_name(&self) -> &str {
        self.title.as_deref().unwrap_or_else(|| {
            self.path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("(file)")
        })
    }

    /// Icon/prefix character for display.
    pub fn icon(&self, ascii: bool) -> &'static str {
        match (&self.kind, ascii) {
            (AttachmentKind::Image, true) => "[img] ",
            (AttachmentKind::Image, false) => "🖼  ",
            (AttachmentKind::Text { .. }, true) => "[txt] ",
            (AttachmentKind::Text { .. }, false) => "📄 ",
            (AttachmentKind::Reference { .. } | AttachmentKind::Fetched { .. }, true) => "[ref] ",
            (AttachmentKind::Reference { .. } | AttachmentKind::Fetched { .. }, false) => "🔗 ",
        }
    }

    /// Text injected into the submitted message (the agent receives the path).
    pub fn to_message_text(&self) -> String {
        match &self.kind {
            AttachmentKind::Image => format!("[Image: {}]", self.path.display()),
            AttachmentKind::Text { bytes } => format!(
                "[Pasted text, {} KB, in {}: read it in full before acting on it]",
                bytes.div_ceil(1024),
                self.path.display()
            ),
            AttachmentKind::Reference { reference } => {
                format!("[Attached: {} ({reference})]", self.display_name())
            }
            AttachmentKind::Fetched { reference, bytes } => format!(
                "[Attached: {} ({reference}), {} KB, in {}: read it in full before acting on it]",
                self.display_name(),
                bytes.div_ceil(1024),
                self.path.display()
            ),
        }
    }

    /// What the pill shows in full: the path, or an item's reference.
    pub fn full_path(&self) -> String {
        match &self.kind {
            AttachmentKind::Reference { reference } => {
                format!("{} ({reference})", self.display_name())
            }
            _ => self.path.display().to_string(),
        }
    }
}

// ── InputEditMode ─────────────────────────────────────────────────────────────

/// What kind of content the input box is currently editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputEditMode {
    Normal,
    Segment,
    Queue,
}

// ── PROMPT_WIDTH ──────────────────────────────────────────────────────────────

/// Columns reserved for the `> ` prompt gutter on the left.
pub const PROMPT_WIDTH: u16 = 2;

// ── Placeholder text ──────────────────────────────────────────────────────────

/// The full empty-input hint, shown when there's room for the whole thing.
const PLACEHOLDER_FULL: &str = "Ask anything... (Enter to send, / for commands)";
/// A shorter fallback for narrower panes.
const PLACEHOLDER_SHORT: &str = "Ask anything...";

/// Pick the widest placeholder candidate that fits completely within `width`
/// columns, falling back to `""` (no hint - just the `> ` prompt) when even
/// the shortest candidate doesn't fit.
///
/// This never returns a *truncated* candidate. A truncated fragment (e.g. a
/// lone "A" cut from "Ask anything...") reads as stray typed content in an
/// otherwise-empty, focused input box - worse than showing no hint at all,
/// since it looks exactly like a bug rather than an intentional placeholder.
fn placeholder_for(width: usize) -> &'static str {
    if width >= PLACEHOLDER_FULL.chars().count() {
        PLACEHOLDER_FULL
    } else if width >= PLACEHOLDER_SHORT.chars().count() {
        PLACEHOLDER_SHORT
    } else {
        ""
    }
}

// ── Voice status ──────────────────────────────────────────────────────────────

/// A dictation in progress, shown on a row of its own above the text.
pub struct VoiceStatus<'a> {
    /// The microphone is open (otherwise the last phrases are being
    /// transcribed).
    pub listening: bool,
    /// Latest levels, oldest first.
    pub levels: &'a [f32],
    /// Text of the open phrase, not yet in the buffer.
    pub provisional: &'a str,
}

impl VoiceStatus<'_> {
    /// The row: label, meter, then the tail of the provisional text, which is
    /// dimmed because it may still change.
    fn line(&self, width: usize, ascii: bool) -> Line<'static> {
        let label = if self.listening {
            "listening "
        } else {
            "transcribing... "
        };
        let mut spans = vec![Span::styled(
            format!("{} {label}", if ascii { "*" } else { "●" }),
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        )];
        let mut used = 2 + label.chars().count();
        if self.listening {
            let ramp: &[char] = if ascii {
                &[' ', '.', ':', '-', '=', '+', '*', '#']
            } else {
                &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
            };
            let meter: String = self
                .levels
                .iter()
                .map(|rms| {
                    let level = (rms * 10.0).sqrt().clamp(0.0, 1.0);
                    ramp[(level * (ramp.len() - 1) as f32).round() as usize]
                })
                .collect();
            used += meter.chars().count() + 2;
            spans.push(Span::styled(meter, Style::default().fg(Color::Green)));
            spans.push(Span::raw("  "));
        }
        let room = width.saturating_sub(used);
        let provisional = self.provisional.replace('\n', " ");
        let skip = provisional.chars().count().saturating_sub(room);
        spans.push(Span::styled(
            provisional.chars().skip(skip).collect::<String>(),
            Style::default()
                .fg(TEXT_DIM)
                .add_modifier(Modifier::DIM | Modifier::ITALIC),
        ));
        Line::from(spans)
    }
}

// ── InputPane widget ──────────────────────────────────────────────────────────

/// Claude-style multi-line input box.
///
/// Layout (top-to-bottom inside the pane area):
///   row 0      : ─────────────── title/hints (top HR, from Block)
///   rows 1..N-2: attachments (one row each), then text lines with `> ` prefix
///   row N-1    : ─────────────── hints + char count (bottom HR, from Block)
pub struct InputPane<'a> {
    pub content: &'a str,
    pub cursor_pos: usize,
    pub scroll_offset: usize,
    pub focused: bool,
    pub ascii: bool,
    pub edit_mode: InputEditMode,
    /// File/image attachments to display as bullet rows above the text.
    pub attachments: &'a [InputAttachment],
    /// Whether the top border is currently being drag-resized.
    pub is_resizing: bool,
    /// Whether the agent is currently generating - shows an "Esc:abort
    /// generation" hint instead of the normal send/newline/history hint.
    pub agent_busy: bool,
    /// A dictation in progress, if any.
    pub voice: Option<VoiceStatus<'a>>,
}

impl Widget for InputPane<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let title: &str = match self.edit_mode {
            InputEditMode::Queue => "Edit queue",
            InputEditMode::Segment => "Edit",
            InputEditMode::Normal => "Input",
        };

        // Hints appear on the bottom border line (right-aligned).
        let hint: &str = match self.edit_mode {
            InputEditMode::Queue => "Enter:update  Esc:cancel",
            InputEditMode::Segment => "Enter:confirm  Esc:cancel",
            InputEditMode::Normal if self.agent_busy => "Esc:abort generation",
            InputEditMode::Normal => "Enter:send  Alt+Enter:newline  ^↑↓:history  ^w k:chat",
        };

        // Character count shown next to the hint.
        let char_count = self.content.chars().count();
        let token_est = char_count / 4;
        let counter_str = if char_count > 0 {
            if self.ascii {
                format!("  {char_count}c ~{token_est}t  ")
            } else {
                format!("  {char_count}c ≈{token_est}t  ")
            }
        } else {
            String::new()
        };

        let block = open_pane_block_resizing(title, self.focused, self.ascii, self.is_resizing);
        let inner = block.inner(area);
        // Clear the inner area first so stale characters from a previous frame
        // (e.g. when content shrinks or scrolls away) are always erased.
        Clear.render(inner, buf);
        block.render(area, buf);

        // Render the hint + counter on the BOTTOM border row (right-aligned).
        // The bottom border is at `area.y + area.height - 1`.
        if area.height >= 2 {
            let bottom_y = area.y + area.height - 1;
            let hint_text = format!("{hint}{counter_str}");
            let hint_chars: String = hint_text
                .chars()
                .take(area.width.saturating_sub(2) as usize)
                .collect();
            Paragraph::new(Line::from(vec![Span::styled(
                hint_chars,
                Style::default().fg(TEXT_DIM),
            )]))
            .alignment(Alignment::Right)
            .render(Rect::new(area.x, bottom_y, area.width, 1), buf);
        }

        if inner.width == 0 || inner.height == 0 {
            return;
        }

        // ── Attachment bullets ────────────────────────────────────────────────
        let voice_row = usize::from(self.voice.is_some());
        let attach_rows = (self.attachments.len() + voice_row).min(inner.height as usize / 2);
        let text_start_y = inner.y + attach_rows as u16;
        if let (Some(voice), true) = (&self.voice, attach_rows > 0) {
            Paragraph::new(voice.line(inner.width as usize, self.ascii))
                .render(Rect::new(inner.x, inner.y, inner.width, 1), buf);
        }
        let text_height = inner.height.saturating_sub(attach_rows as u16);

        let shown = attach_rows.saturating_sub(voice_row);
        for (i, att) in self.attachments.iter().take(shown).enumerate() {
            let y = inner.y + (voice_row + i) as u16;
            let icon = att.icon(self.ascii);
            let name = att.display_name();
            let full = att.full_path();
            let avail = inner.width.saturating_sub(2) as usize;
            let display = if full.len() > avail && name.len() < avail {
                format!("{icon}{name}")
            } else {
                let s: String = format!("{icon}{full}").chars().take(avail).collect();
                s
            };
            buf.set_string(
                inner.x,
                y,
                &display,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::ITALIC),
            );
        }

        let Some(InputText {
            rect: text_rect,
            wrap,
            scroll,
            scrollbar: needs_scrollbar,
        }) = input_text(
            inner,
            attach_rows,
            self.content,
            self.cursor_pos,
            self.scroll_offset,
        )
        else {
            return;
        };
        let effective_text_width = text_rect.width;
        let visible_height = text_rect.height as usize;
        let total_lines = wrap.lines.len();
        let text_width = inner.width.saturating_sub(PROMPT_WIDTH);

        // Prompt style - brand-colored `>` prompt.
        let prompt_focused = Style::default().fg(BAR_AGENT).add_modifier(Modifier::BOLD);
        let prompt_unfocused = Style::default().fg(TEXT_DIM);
        let prompt_str = "> ";
        let cont_str = "  "; // continuation lines: indent to align under text

        let prompt_x = inner.x;
        let text_x = inner.x + PROMPT_WIDTH;

        // Show placeholder text when content is empty.
        if wrap.lines.is_empty() || (wrap.lines.len() == 1 && wrap.lines[0].is_empty()) {
            if text_height > 0 {
                buf.set_string(
                    prompt_x,
                    text_start_y,
                    prompt_str,
                    if self.focused {
                        prompt_focused
                    } else {
                        prompt_unfocused
                    },
                );
                let placeholder = placeholder_for(effective_text_width as usize);
                if !placeholder.is_empty() {
                    buf.set_string(
                        text_x,
                        text_start_y,
                        placeholder,
                        Style::default().fg(TEXT_DIM).add_modifier(Modifier::DIM),
                    );
                }
            }
        } else {
            for (vis_row, wrapped_line) in wrap
                .lines
                .iter()
                .skip(scroll)
                .take(visible_height)
                .enumerate()
            {
                let y = text_start_y + vis_row as u16;
                // Render the `>` prefix for the first visible line; `  ` for rest.
                let (prefix, prefix_style) = if vis_row == 0 && scroll == 0 {
                    (
                        prompt_str,
                        if self.focused {
                            prompt_focused
                        } else {
                            prompt_unfocused
                        },
                    )
                } else {
                    (cont_str, Style::default())
                };
                buf.set_string(prompt_x, y, prefix, prefix_style);

                // Render the text content.
                let text_line = Line::from(wrapped_line.clone());
                Paragraph::new(text_line)
                    .style(Style::default().bg(BG))
                    .render(Rect::new(text_x, y, effective_text_width, 1), buf);
            }
        }

        // ── Scrollbar ─────────────────────────────────────────────────────────
        if needs_scrollbar && text_width > 1 {
            let sb_x = text_x + effective_text_width;
            let sb_area = Rect::new(sb_x, text_start_y, 1, text_height);
            let scrollable_range = total_lines.saturating_sub(visible_height) + 1;
            let mut sb_state = ScrollbarState::new(scrollable_range)
                .position(scroll)
                .viewport_content_length(visible_height);
            sven_scrollbar().render(sb_area, buf, &mut sb_state);
        }
    }
}

// ── input_cursor_screen_pos ───────────────────────────────────────────────────

/// Compute the screen position of the text cursor within the input pane.
///
/// Accounts for the 2-column `> ` prompt and attachment rows.
#[allow(clippy::too_many_arguments)]
pub fn input_cursor_screen_pos(
    area: Rect,
    content: &str,
    cursor_pos: usize,
    scroll_offset: usize,
    focused: bool,
    ascii: bool,
    edit_mode: InputEditMode,
    attachment_count: usize,
) -> Option<(u16, u16)> {
    if !focused {
        return None;
    }
    let title: &str = match edit_mode {
        InputEditMode::Queue => "Edit queue",
        InputEditMode::Segment => "Edit",
        InputEditMode::Normal => "Input",
    };
    let block = open_pane_block(title, focused, ascii);
    let inner = block.inner(area);
    let text = input_text(inner, attachment_count, content, cursor_pos, scroll_offset)?;
    let cursor_row = text.wrap.cursor_row;
    if cursor_row < text.scroll || cursor_row >= text.scroll + usize::from(text.rect.height) {
        return None;
    }
    let vis_row = (cursor_row - text.scroll) as u16;
    let col = (text.wrap.cursor_col as u16).min(text.rect.width.saturating_sub(1));
    Some((text.rect.x + col, text.rect.y + vis_row))
}

/// Where the input box shows its text (TXT-1, TXT-2): the cells right of
/// the prompt and under the attachment rows, the text wrapped to them, and
/// how far it is scrolled.
pub(crate) struct InputText {
    pub rect: Rect,
    pub wrap: WrapState,
    pub scroll: usize,
    /// A scrollbar takes the last column of the box's text cells.
    pub scrollbar: bool,
}

/// The text cells of an input box whose inside is `inner`, under
/// `rows_above` rows of attachments and dictation; none when it has no room.
pub(crate) fn input_text(
    inner: Rect,
    rows_above: usize,
    content: &str,
    cursor_pos: usize,
    scroll_offset: usize,
) -> Option<InputText> {
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let attach_rows = rows_above.min(inner.height as usize / 2) as u16;
    let text_height = inner.height.saturating_sub(attach_rows);
    let text_width = inner.width.saturating_sub(PROMPT_WIDTH);
    if text_width == 0 || text_height == 0 {
        return None;
    }
    let visible_height = text_height as usize;
    let probe = wrap_content(content, text_width as usize, cursor_pos);
    let scrollbar = probe.lines.len() > visible_height && text_width > 1;
    let (wrap, width) = if scrollbar {
        (
            wrap_content(content, usize::from(text_width - 1), cursor_pos),
            text_width - 1,
        )
    } else {
        (probe, text_width)
    };
    let scroll = scroll_offset.min(wrap.lines.len().saturating_sub(visible_height));
    Some(InputText {
        rect: Rect::new(
            inner.x + PROMPT_WIDTH,
            inner.y + attach_rows,
            width,
            text_height,
        ),
        wrap,
        scroll,
        scrollbar,
    })
}

// ─── Unit tests ──────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;

    fn empty_pane(focused: bool) -> InputPane<'static> {
        InputPane {
            content: "",
            cursor_pos: 0,
            scroll_offset: 0,
            focused,
            ascii: false,
            edit_mode: InputEditMode::Normal,
            attachments: &[],
            is_resizing: false,
            agent_busy: false,
            voice: None,
        }
    }

    /// The exact bug report: at the pane's narrowest legal width
    /// (`inner.width == 3`, so `text_width == inner.width - PROMPT_WIDTH ==
    /// 1`), the placeholder used to be truncated to its first character -
    /// literally "A" from "Ask anything..." - which reads as stray typed
    /// content and vanishes the instant the user types (since the
    /// placeholder branch stops applying). The fix: don't render a
    /// truncated fragment at all.
    #[test]
    fn narrow_pane_does_not_render_a_truncated_placeholder_fragment() {
        // Block borders are TOP|BOTTOM only (see open_pane_block_resizing),
        // so inner.width == area.width and inner.height == area.height - 2.
        // area.width=3 -> inner.width=3 -> text_width=1.
        let area = Rect::new(0, 0, 3, 3);
        let mut buf = Buffer::empty(area);
        empty_pane(true).render(area, &mut buf);

        // The text row is at inner.y (=1) + 0 attachment rows; the
        // placeholder (if rendered at all) starts at inner.x + PROMPT_WIDTH.
        let text_y = area.y + 1;
        let text_x = area.x + PROMPT_WIDTH;
        let cell = &buf[(text_x, text_y)];
        assert_ne!(
            cell.symbol(),
            "A",
            "a single truncated placeholder character must never be rendered"
        );
    }

    /// Guard against the fix over-correcting: a pane with plenty of room
    /// must still show the full placeholder hint, unmodified.
    #[test]
    fn wide_pane_still_renders_the_full_placeholder() {
        let area = Rect::new(0, 0, 80, 3);
        let mut buf = Buffer::empty(area);
        empty_pane(true).render(area, &mut buf);

        let text_y = area.y + 1;
        let text_x = area.x + PROMPT_WIDTH;
        let mut rendered = String::new();
        for i in 0..48u16 {
            rendered.push_str(buf[(text_x + i, text_y)].symbol());
        }
        assert!(
            rendered.starts_with("Ask anything..."),
            "the full placeholder must render when there's room: {rendered:?}"
        );
    }

    // ── placeholder_for: the ladder itself, in isolation ────────────────────

    #[test]
    fn placeholder_for_never_returns_a_truncated_candidate() {
        // For every width, whatever comes back must either be empty or be
        // rendered in full - never a byte/char-level slice of a candidate.
        for width in 0..=PLACEHOLDER_FULL.chars().count() + 5 {
            let hint = placeholder_for(width);
            assert!(
                hint.is_empty() || hint == PLACEHOLDER_FULL || hint == PLACEHOLDER_SHORT,
                "width {width} produced a fragment: {hint:?}"
            );
            assert!(
                hint.chars().count() <= width,
                "width {width} produced a hint wider than the pane: {hint:?}"
            );
        }
    }

    #[test]
    fn placeholder_for_full_width_returns_full_text() {
        assert_eq!(
            placeholder_for(PLACEHOLDER_FULL.chars().count()),
            PLACEHOLDER_FULL
        );
    }

    #[test]
    fn placeholder_for_mid_width_falls_back_to_short_text() {
        // Wide enough for the short fallback, too narrow for the full hint.
        let width = PLACEHOLDER_SHORT.chars().count();
        assert_eq!(placeholder_for(width), PLACEHOLDER_SHORT);
        assert_eq!(
            placeholder_for(PLACEHOLDER_FULL.chars().count() - 1),
            PLACEHOLDER_SHORT
        );
    }

    #[test]
    fn placeholder_for_narrow_width_returns_nothing() {
        assert_eq!(placeholder_for(PLACEHOLDER_SHORT.chars().count() - 1), "");
        assert_eq!(placeholder_for(1), "");
        assert_eq!(placeholder_for(0), "");
    }

    #[test]
    fn busy_agent_shows_abort_hint_instead_of_send_hint() {
        let area = Rect::new(0, 0, 80, 3);
        let mut buf = Buffer::empty(area);
        InputPane {
            agent_busy: true,
            ..empty_pane(true)
        }
        .render(area, &mut buf);

        let bottom_y = area.y + area.height - 1;
        let mut rendered = String::new();
        for x in 0..area.width {
            rendered.push_str(buf[(x, bottom_y)].symbol());
        }
        assert!(
            rendered.contains("Esc:abort generation"),
            "busy hint must be shown on the bottom border: {rendered:?}"
        );
        assert!(
            !rendered.contains("Enter:send"),
            "the idle hint must not also be shown: {rendered:?}"
        );
    }

    fn rows(buf: &Buffer, area: Rect) -> Vec<String> {
        (area.y..area.y + area.height)
            .map(|y| (0..area.width).map(|x| buf[(x, y)].symbol()).collect())
            .collect()
    }

    #[test]
    fn a_dictation_shows_label_meter_and_dimmed_provisional_text_above_the_input() {
        let area = Rect::new(0, 0, 60, 5);
        let mut buf = Buffer::empty(area);
        let levels = [0.0, 0.0, 0.0, 0.0, 0.01, 0.05, 0.1, 0.2];
        InputPane {
            content: "fix",
            cursor_pos: 3,
            voice: Some(VoiceStatus {
                listening: true,
                levels: &levels,
                provisional: "the login bug",
            }),
            ..empty_pane(true)
        }
        .render(area, &mut buf);
        let rows = rows(&buf, area);
        assert!(rows[1].contains("listening"), "{rows:?}");
        assert!(rows[1].contains('█'), "meter: {rows:?}");
        assert!(rows[1].contains("the login bug"), "{rows:?}");
        assert!(
            rows[2].contains("> fix"),
            "the buffer is untouched: {rows:?}"
        );
        assert!(
            !rows[2].contains("login"),
            "provisional text is not in the buffer"
        );
        let at = rows[1].find("the login").unwrap();
        let x = rows[1][..at].chars().count() as u16;
        assert!(
            buf[(x, 1)].modifier.contains(Modifier::DIM),
            "provisional is dimmed"
        );
        assert!(
            !buf[(2, 1)].modifier.contains(Modifier::DIM),
            "the label is not"
        );
    }

    #[test]
    fn the_status_row_shows_the_tail_of_provisional_text_that_does_not_fit() {
        let status = VoiceStatus {
            listening: false,
            levels: &[],
            provisional: "one two three four five six",
        };
        let line: String = status
            .line(30, false)
            .spans
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert!(line.starts_with("● transcribing..."), "{line}");
        assert!(
            line.ends_with("five six") && !line.contains("one"),
            "{line}"
        );
        assert!(line.chars().count() <= 30, "{line}");
    }
}
