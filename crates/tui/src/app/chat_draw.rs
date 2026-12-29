// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The conversation's column as the chat view draws it in its pane
//! (SL-SPEC-012 D-02, ARC-6): the attention line, the transcript or the
//! welcome screen, the queue, the input box and the search bar, below the pane's title row. The title row is the chrome's
//! (`render.rs`), drawn as the column's top rule always was.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};

use crate::keymap::Scope;
use crate::markdown::StyledLines;
use crate::theme::open_pane_block;
use crate::ui::FocusPane;
use crate::{
    app::App,
    layout::AppLayout,
    ui::{
        input_cursor_screen_pos, nvim_cursor_screen_pos, ChatPane, InputEditMode, InputPane,
        QueueItem, QueuePanel, SearchBar, WelcomeScreen,
    },
    windows::view::{ChatSurface, Title},
};

/// Draws `widget` into `area`.
fn put(buf: &mut Buffer, widget: impl Widget, area: Rect) {
    widget.render(area, buf);
}

/// The embedded Neovim's screen for this frame, when Neovim draws the
/// transcript.
pub(crate) struct NvimFrame<'a> {
    pub lines: &'a StyledLines,
    pub scroll: usize,
    pub cursor: Option<(u16, u16)>,
}

/// The column of the application's one conversation, lent to the chat view
/// for one frame.
pub(crate) struct ChatColumn<'a> {
    pub app: &'a App,
    pub nvim: NvimFrame<'a>,
}

impl App {
    /// The layout of the chat's column in the pane `pane` (title row
    /// included): the column's top rule is the pane's title row, and the
    /// row above it stands for the status line the layout always reserved.
    pub(crate) fn chat_layout_in(&self, pane: Rect) -> AppLayout {
        let with_status = Rect {
            y: pane.y.saturating_sub(1),
            height: pane.height + u16::from(pane.y > 0),
            ..pane
        };
        self.column_layout_for(with_status)
    }
}

impl ChatSurface for ChatColumn<'_> {
    fn chat_title(&self) -> Title {
        let count = self.app.chat.segments().len();
        Title {
            name: if count > 0 {
                format!("Chat  [{count} msgs]")
            } else {
                "Chat".to_string()
            },
            // The agents panel is gone; the title says when agents run, so
            // the person knows there is something to open (AGT-3).
            state: match self.app.active_snapshot().map_or(0, |s| {
                s.agents
                    .values()
                    .filter(|a| a.state == sven_interaction::snapshot::AgentState::Running)
                    .count()
            }) {
                0 => String::new(),
                1 => "1 agent".into(),
                n => format!("{n} agents"),
            },
            lit: self.app.ui.focus == FocusPane::Chat,
        }
    }

    fn chat_scopes(&self) -> &'static [Scope] {
        self.app.key_context().scopes()
    }

    fn text_areas(&self, area: Rect) -> Vec<crate::windows::selection::TextArea> {
        self.app.chat_text_areas(area)
    }

    fn text_cursor(&self) -> (usize, crate::windows::selection::At) {
        self.app.chat_text_cursor()
    }

    fn draw_column(&self, area: Rect, buf: &mut Buffer, focused: bool) -> Option<Position> {
        let app = self.app;
        let ascii = app.ascii();
        let pane = Rect {
            y: area.y.saturating_sub(1),
            height: area.height + 1,
            ..area
        };
        let layout = app.chat_layout_in(pane);
        let nvim_lines = self.nvim.lines;
        let nvim_draw_scroll = self.nvim.scroll;
        let nvim_cursor = self.nvim.cursor;
        let mut screen_cursor = None;
        // ── Attention bar: what waits for the person ─────────────────────────
        if let Some((first, more)) = app.attention_line() {
            put(
                buf,
                crate::ui::attention_bar::AttentionBar {
                    first: &first,
                    more,
                    hint: "",
                    ascii,
                },
                layout.attention_bar,
            );
        }

        // ── Chat pane ─────────────────────────────────────────────────────────
        // Show the welcome screen when the chat is empty and the agent is idle.
        let show_welcome = app.chat.segments().is_empty()
            && app.chat.streaming_buffer.is_empty()
            && !app.agent.busy
            && !app.loading_conversation()
            && app.nvim.disabled;

        if show_welcome {
            let mode_label = app.session.mode.to_string();
            let mode_style = crate::theme::mode_style(app.session.mode);
            put(
                buf,
                WelcomeScreen {
                    model_name: &app.session.model_display,
                    mode_label: &mode_label,
                    mode_style,
                },
                layout.chat_pane,
            );
        }

        let lines_to_draw = if !nvim_lines.is_empty() {
            nvim_lines
        } else {
            &app.chat.lines
        };
        let editing_range = app
            .edit
            .message_index
            .and_then(|idx| app.chat.segment_line_ranges.get(idx))
            .copied();

        let auto_scroll_paused = !app.chat.auto_scroll && !app.chat.lines.is_empty();
        let highlight_line_range = (app.ui.focus == FocusPane::Chat && app.nvim.disabled)
            .then(|| app.focused_item_range())
            .flatten();
        if !show_welcome {
            put(
                buf,
                ChatPane {
                    lines: lines_to_draw,
                    scroll_offset: nvim_draw_scroll,
                    focused: focused && app.ui.focus == FocusPane::Chat,
                    top_rule: false,
                    ascii,
                    search_query: &app.ui.search.query,
                    search_matches: &app.ui.search.matches,
                    search_current: app.ui.search.current,
                    search_regex: app.ui.search.regex.as_ref(),
                    editing_line_range: editing_range,
                    segment_count: app.chat.segments().len(),
                    auto_scroll_paused,
                    highlight_line_range,
                },
                layout.chat_pane,
            );
            // The conversation is being read off this task (RSP-3).
            if app.loading_conversation() {
                let inner = open_pane_block("Chat", false, ascii).inner(layout.chat_pane);
                put(
                    buf,
                    ratatui::widgets::Paragraph::new("Loading conversation...").style(
                        ratatui::style::Style::default()
                            .add_modifier(ratatui::style::Modifier::DIM),
                    ),
                    inner,
                );
            }
        } // end if !show_welcome

        // Neovim cursor (placed after chat widget renders).
        if let Some(cursor) = nvim_cursor {
            let block_inner = {
                let block = open_pane_block("Chat", app.ui.focus == FocusPane::Chat, ascii);
                block.inner(layout.chat_pane)
            };
            if let Some(pos) = nvim_cursor_screen_pos(
                block_inner,
                cursor,
                nvim_draw_scroll,
                focused && app.ui.focus == FocusPane::Chat,
            ) {
                screen_cursor = Some(Position::from(pos));
            }
        }

        // ── Input pane ────────────────────────────────────────────────────────
        let edit_mode = if app.edit.queue_index.is_some() {
            InputEditMode::Queue
        } else if app.edit.message_index.is_some() {
            InputEditMode::Segment
        } else {
            InputEditMode::Normal
        };
        let in_edit = edit_mode != InputEditMode::Normal;
        let (content, cursor_pos, scroll) = if in_edit {
            (
                app.edit.buffer.as_str(),
                app.edit.cursor,
                app.edit.scroll_offset,
            )
        } else {
            (
                app.input.buffer.as_str(),
                app.input.cursor,
                app.input.scroll_offset,
            )
        };

        // Suppress input cursor when a modal owns it.
        let input_cursor_active = focused
            && (app.ui.focus == FocusPane::Input || in_edit)
            && app.ui.question_modal.is_none()
            && app.ui.confirm_modal.is_none();

        let voice_status = app.voice_status();
        let voice_rows = usize::from(voice_status.is_some());
        put(
            buf,
            InputPane {
                content,
                cursor_pos,
                scroll_offset: scroll,
                focused: app.ui.focus == FocusPane::Input || in_edit,
                ascii,
                edit_mode,
                attachments: &app.input.attachments,
                is_resizing: matches!(
                    app.layout.resize_drag,
                    Some(crate::app::layout_cache::ResizeDrag::InputHeight { .. })
                ),
                agent_busy: app.agent.busy,
                voice: voice_status,
            },
            layout.input_pane,
        );

        if input_cursor_active {
            if let Some(pos) = input_cursor_screen_pos(
                layout.input_pane,
                content,
                cursor_pos,
                scroll,
                true,
                ascii,
                edit_mode,
                app.input.attachments.len() + voice_rows,
            ) {
                screen_cursor = Some(Position::from(pos));
            }
        }

        // ── Queue panel ───────────────────────────────────────────────────────
        if !app.queue.messages.is_empty() {
            let model_labels: Vec<Option<String>> = app
                .queue
                .messages
                .iter()
                .map(|qm| qm.model_transition.as_ref().map(|d| d.display_label()))
                .collect();
            let items: Vec<QueueItem> = app
                .queue
                .messages
                .iter()
                .zip(&model_labels)
                .map(|(qm, label)| QueueItem {
                    content: &qm.content,
                    model_label: label.as_deref(),
                    mode_label: qm.mode_transition,
                })
                .collect();
            put(
                buf,
                QueuePanel {
                    items: &items,
                    selected: app.queue.selected,
                    editing: app.edit.queue_index,
                    focused: app.ui.focus == FocusPane::Queue,
                    ascii,
                },
                layout.queue_pane,
            );
        }

        // ── Search bar ────────────────────────────────────────────────────────
        if app.ui.search.active {
            put(
                buf,
                SearchBar {
                    query: &app.ui.search.query,
                    match_count: app.ui.search.matches.len(),
                    current_match: app.ui.search.current,
                },
                layout.search_bar,
            );
        }

        screen_cursor
    }
}
