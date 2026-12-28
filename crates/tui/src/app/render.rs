// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Drawing the whole terminal into a ratatui [`Frame`]: the status line,
//! the panes of the tab with their chrome (`view_host.rs`), then the floats
//! over them in their order (SL-SPEC-012 T-07).

use ratatui::Frame;

use crate::{
    app::App,
    markdown::StyledLines,
    ui::{
        CompletionMenu, ConfirmModalView, HelpOverlay, QuestionModalView, StatusBar, ToastStack,
        WhichKeyOverlay,
    },
};

impl App {
    /// What the agent is doing, for the status bar: the running tool, the
    /// model request it is waiting on, its thinking, or a passing notice.
    pub(crate) fn activity_label(&self) -> Option<&str> {
        self.agent
            .current_tool
            .as_deref()
            .or(self.agent.model_waiting.as_deref())
            .or(self.chat.streaming_is_thinking.then_some("Thinking"))
            .or(self.agent.notice.as_deref())
    }

    /// Render the entire TUI into `frame`.
    ///
    /// `nvim_lines`      - rendered Neovim grid lines (empty when no nvim).
    /// `nvim_draw_scroll`- scroll offset used when drawing nvim lines.
    /// `nvim_cursor`     - Neovim cursor position (row, col) in grid space.
    pub(crate) fn view(
        &mut self,
        frame: &mut Frame,
        nvim_lines: &StyledLines,
        nvim_draw_scroll: usize,
        nvim_cursor: Option<(u16, u16)>,
    ) {
        self.draw_view(frame, nvim_lines, nvim_draw_scroll, nvim_cursor);
        if self.no_color {
            strip_colours(frame.buffer_mut());
        }
    }

    fn draw_view(
        &mut self,
        frame: &mut Frame,
        nvim_lines: &StyledLines,
        nvim_draw_scroll: usize,
        nvim_cursor: Option<(u16, u16)>,
    ) {
        let ascii = self.ascii();
        let layout = self.layout_for(frame.area());
        // Clean up expired toasts every frame.
        self.ui.prune_toasts();

        // ── Status bar ────────────────────────────────────────────────────────
        let status_model_name: &str = &self.session.model_display;
        let summary = self.status_summary();
        let hint = self.status_hint();
        // With two panes or more, the key to the next one (STA-6).
        let window_hint = (self.tab.len() > 1)
            .then(|| {
                self.keymap
                    .keys_for(
                        crate::keymap::Scope::Global,
                        &crate::keys::Action::FocusNextPane,
                    )
                    .map(|k| format!("{k} next pane"))
            })
            .flatten();

        frame.render_widget(
            StatusBar {
                model_name: status_model_name,
                mode: self.session.mode,
                context_pct: self.agent.context_pct,
                total_context_pct: self.agent.total_context_pct,
                total_context_tokens: self.agent.total_context_tokens,
                total_output_tokens: self.agent.total_output_tokens,
                total_cost_usd: self
                    .sessions
                    .total_cost_including_children(&self.sessions.active_id),
                cache_hit_pct: self.agent.cache_hit_pct,
                agent_busy: self.agent.busy,
                current_tool: self.activity_label(),
                ascii,
                spinner_frame: self.agent.spinner_frame,
                streaming_tokens: self.agent.streaming_tokens,
                summary: summary.as_deref(),
                hint: &hint,
                window_hint: window_hint.as_deref(),
                record: self.record.as_deref(),
            },
            layout.status_bar,
        );

        // ── The panes of the tab, each with its title row ──────────────────
        let area = frame.area();
        self.ui.screen_area = area;
        self.draw_tab_line(area, frame.buffer_mut(), ascii);
        let tab_area = self.tab_area_of(area);
        let nvim = crate::app::chat_draw::NvimFrame {
            lines: nvim_lines,
            scroll: nvim_draw_scroll,
            cursor: nvim_cursor,
        };
        if let Some(pos) = self.draw_panes(tab_area, frame.buffer_mut(), &nvim) {
            frame.set_cursor_position(pos);
        }
        self.draw_menu(frame.buffer_mut());
        self.draw_prompt(frame.buffer_mut());
        self.draw_attach_picker(frame.buffer_mut());
        self.draw_file_dialog(frame.buffer_mut());

        // ── Completion overlay ────────────────────────────────────────────────
        if let Some(ref mut overlay) = self.ui.completion {
            frame.render_widget(
                CompletionMenu {
                    overlay,
                    input_pane: layout.input_pane,
                    ascii,
                },
                frame.area(),
            );
        }

        // ── Help overlay ──────────────────────────────────────────────────────
        if self.ui.show_help {
            let scope = self.key_context().pane;
            frame.render_widget(
                HelpOverlay {
                    ascii,
                    keymap: &self.keymap,
                    scope,
                },
                frame.area(),
            );
        }

        // ── Command palette ───────────────────────────────────────────────────
        if let Some(state) = &self.ui.palette {
            let entries = self.palette_shown();
            frame.render_widget(
                crate::ui::palette::PaletteOverlay {
                    filter: &state.filter,
                    entries: &entries,
                    selected: state.selected,
                    ascii,
                },
                frame.area(),
            );
        }

        // ── Question modal ────────────────────────────────────────────────────
        if let Some(modal) = &self.ui.question_modal {
            let result = QuestionModalView {
                questions: &modal.questions,
                current_q: modal.current_q,
                selected_options: &modal.selected_options,
                other_selected: modal.other_selected,
                other_input: &modal.other_input,
                other_cursor: modal.other_cursor,
                focused_option: modal.focused_option,
                link: modal.link().map(|link| link.url.as_str()),
                ascii,
            }
            .render_with_cursor(frame.area(), frame.buffer_mut());
            if let Some(pos) = result.pos {
                frame.set_cursor_position(pos);
            }
        }

        // ── Confirm modal ─────────────────────────────────────────────────────
        if let Some(modal) = &self.ui.confirm_modal {
            frame.render_widget(
                ConfirmModalView {
                    title: &modal.title,
                    message: &modal.message,
                    confirm_label: &modal.confirm_label,
                    cancel_label: &modal.cancel_label,
                    focused_button: modal.focused_button,
                    has_action: modal.has_action(),
                    ascii,
                    border_color: modal.border_color,
                },
                frame.area(),
            );
        }

        // ── Which-key popup (Ctrl+w chord hint) ──────────────────────────────
        if !self.ui.pending_keys.is_empty() {
            let context = self.key_context();
            frame.render_widget(
                WhichKeyOverlay {
                    ascii,
                    pending: crate::keymap::show(&self.ui.pending_keys),
                    items: self
                        .keymap
                        .continuations(context.scopes(), &self.ui.pending_keys),
                },
                frame.area(),
            );
        }

        // ── Toast notifications ───────────────────────────────────────────────
        if !self.ui.toasts.is_empty() {
            frame.render_widget(
                ToastStack {
                    toasts: &self.ui.toasts,
                    ascii,
                },
                frame.area(),
            );
        }
    }
}

/// `NO_COLOR` (no-color.org): every cell keeps its text and its emphasis
/// (bold, reversed, underlined) but loses its colours. Nothing the terminal
/// draws depends on colour alone (SL-SPEC-004 VIS-3), so nothing is lost.
pub(crate) fn strip_colours(buf: &mut ratatui::buffer::Buffer) {
    use ratatui::style::Color;
    for cell in &mut buf.content {
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
        cell.underline_color = Color::Reset;
    }
}
