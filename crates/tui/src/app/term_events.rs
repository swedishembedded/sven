// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Terminal event handler: keyboard, mouse, and resize dispatch.
//!
//! Routing contract
//! ────────────────
//! `handle_term_event` translates raw terminal events into [`Action`]s and
//! immediately calls `dispatch`.  It **must not** mutate `App` state directly
//! (except for the three stateful cases listed below).
//!
//! The only direct mutations allowed here are:
//!  1. `self.ui.show_help = false` (single-field clear, no logic)
//!  2. `self.layout.resize_drag` and `self.prefs.*` - border-drag state machine
//!     that spans multiple events and cannot be expressed as a single `Action`.
//!  3. `self.ui.pending_keys` - the keys of a sequence begun but not finished.
//!
//! Everything else goes through `mouse_to_action()` → `dispatch()`.

use crossterm::event::{Event, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use crate::ui::FocusPane;
use crate::{
    app::hit_test::{hit_test, HitArea},
    app::input_state::is_image_path,
    app::layout_cache::ResizeDrag,
    app::App,
    input::to_nvim_notation,
    keymap::{Chord, KeyContext, Scope},
    keys::Action,
    ui::input_pane::InputAttachment,
};

use super::dispatch_input::prev_char_boundary;

impl App {
    // ── Terminal event handler ────────────────────────────────────────────────

    /// Takes one event of the terminal; whether to quit. A person's key or
    /// click that moves the cursor of the view in focus publishes its
    /// selection (SL-SPEC-012 SEL-1).
    pub(crate) async fn handle_term_event(&mut self, event: Event) -> bool {
        if !matches!(event, Event::Key(_) | Event::Mouse(_)) {
            return self.take_term_event(event).await;
        }
        let before = self.before_input();
        let quit = self.take_term_event(event).await;
        // A click or a key may have put focus on another chat pane: its
        // conversation is put in use (ARC-6).
        self.follow_chat_focus().await;
        self.publish_selection(before);
        self.save_windows();
        quit
    }

    async fn take_term_event(&mut self, event: Event) -> bool {
        if matches!(event, Event::Key(_) | Event::Paste(_) | Event::Mouse(_)) {
            if let Some(used) = &self.presence_activity {
                used.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        match event {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                // Raw-event trace: the single place to look when a terminal's
                // keyboard-protocol handshake goes wrong and a legacy escape
                // sequence (e.g. `ESC [ A` for Up) gets misparsed into a
                // literal character instead of a `KeyCode::Up`. Enable with
                // `RUST_LOG=sven_tui::app::term_events=trace`.
                tracing::trace!(code = ?k.code, modifiers = ?k.modifiers, "raw key event");

                if self.ui.show_help {
                    self.ui.show_help = false;
                    return false;
                }

                // The floats take every key while open (FLT-1): the
                // palette, a question, a confirmation.
                // The attachment picker takes every key while it is open.
                if self.ui.attach.is_some() {
                    return self.handle_picker_key(&k).await;
                }
                // The file dialog takes every key while it is open (FLT-1).
                if self.ui.files.is_some() {
                    return self.handle_file_key(&k).await;
                }
                // A prompt takes every key while it is open (FLT-1).
                if self.ui.prompt.is_some() {
                    return self.handle_prompt_key(&k).await;
                }
                // The menu takes every key while it is open (FLT-1).
                if self.ui.menu.is_some() {
                    return self.handle_menu_key(&k).await;
                }
                if self.ui.palette.is_some() {
                    return self.handle_palette_key(&k).await;
                }
                if self.ui.question_modal.is_some() {
                    return self.handle_modal_key(k);
                }
                if self.ui.confirm_modal.is_some() {
                    return self.handle_confirm_modal_key(k).await;
                }
                // `Esc` clears a selection shown in a pane before it does
                // anything else there (SLC-3).
                if k.code == crossterm::event::KeyCode::Esc
                    && k.modifiers.is_empty()
                    && self.ui.selection.take().is_some()
                {
                    return false;
                }
                // A pane that is not the chat, and the resize mode, take the
                // key in their own scopes (KEYW-3); the chat's keys follow.
                if !self.chat_has_focus() || self.ui.resizing {
                    return self.pane_key(&k).await;
                }

                let chord = Chord::of(&k);
                let in_search = self.ui.search.active;
                if self.ui.focus == FocusPane::Chat
                    && !in_search
                    && self.ui.pending_keys.is_empty()
                    && self.nvim.bridge.is_some()
                    && !self.keymap.reserved_from_editor(chord)
                {
                    if let Some(nvim_key) = to_nvim_notation(&k) {
                        if let Some(nvim_bridge) = &self.nvim.bridge {
                            let mut bridge = nvim_bridge.lock().await;
                            if let Err(e) = bridge.send_input(&nvim_key).await {
                                tracing::error!("Failed to send key to Neovim: {}", e);
                            }
                        }
                        return false;
                    }
                }

                let context = self.key_context();
                match self
                    .keymap
                    .press(&context, &mut self.ui.pending_keys, chord)
                {
                    Some(action) => self.dispatch(action).await,
                    None => false,
                }
            }

            Event::Mouse(mouse) => {
                // The file dialog takes the mouse while it is open (FDL-2).
                if self.ui.files.is_some() {
                    self.file_mouse(&mouse);
                    return false;
                }
                // An open menu takes the click: an entry chooses, anywhere
                // else closes it (MNU-3).
                if self.ui.menu.is_some() {
                    return self.menu_mouse(&mouse).await;
                }
                // A right click opens the menu of what it is on (MNU-1).
                if mouse.kind
                    == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Right)
                {
                    if let Some(id) = self.pane_at(mouse.column, mouse.row) {
                        self.tab.set_focus(id);
                        if Some(id) == self.chat_pane() {
                            self.highlight_chat_row(mouse.row);
                        }
                        self.open_menu(
                            id,
                            Some(ratatui::layout::Position::new(mouse.column, mouse.row)),
                        );
                    }
                    return false;
                }
                // A click on a tab's name shows that tab (MOU-2).
                if matches!(
                    mouse.kind,
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                ) && self.tab_line_click(mouse.column, mouse.row)
                {
                    return false;
                }
                // ── A click focuses the pane under the pointer and the
                // wheel scrolls it (MOU-1, MOU-4); a pane that is not the
                // chat takes the event itself.
                if let Some(quit) = self.pane_mouse(&mouse).await {
                    return quit;
                }

                // ── Pane border resize (stateful drag; spans multiple events) ─
                //
                // All border hit detection goes through `hit_test` - the single
                // authoritative path.  The anchor offset recorded on `Down`
                // keeps the border locked to the exact grab point during `Drag`.
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        let hit = hit_test(
                            &self.layout,
                            mouse.column,
                            mouse.row,
                            self.chat.scroll_offset,
                            self.queue.messages.len(),
                        );
                        if hit == HitArea::InputBorder {
                            let anchor = mouse.row as i16 - self.layout.input_pane.y as i16;
                            self.layout.resize_drag = Some(ResizeDrag::InputHeight {
                                anchor_offset: anchor,
                            });
                            return false;
                        }
                    }
                    MouseEventKind::Drag(MouseButton::Left) => match self.layout.resize_drag {
                        Some(ResizeDrag::InputHeight { anchor_offset }) => {
                            self.prefs
                                .drag_input_height(mouse.row, anchor_offset, &self.layout);
                            return false;
                        }
                        None => {}
                    },
                    MouseEventKind::Up(MouseButton::Left) if self.layout.resize_drag.is_some() => {
                        self.layout.resize_drag = None;
                        return false;
                    }
                    _ => {}
                }

                // ── Route remaining events through mouse_to_action → dispatch ─
                if let Some(action) = self.mouse_to_action(mouse) {
                    return self.dispatch(action).await;
                }
                false
            }

            Event::Resize(width, height) => {
                let layout = self.layout_for(Rect::new(0, 0, width, height));
                self.cache_layout(&layout);
                if let Some(nvim_bridge) = &self.nvim.bridge {
                    let chat_width = layout.chat_pane.width.saturating_sub(2);
                    let chat_height = layout.chat_inner_height();
                    let mut bridge = nvim_bridge.lock().await;
                    if let Err(e) = bridge.resize(chat_width, chat_height).await {
                        tracing::error!("Failed to resize Neovim UI: {}", e);
                    }
                }
                self.rerender_chat().await;
                false
            }

            // ── Bracketed paste ───────────────────────────────────────────────
            Event::Paste(text) => {
                // Normalise line endings first.
                let normalised: String = text.replace("\r\n", "\n").replace('\r', "\n");

                // Text that would make the message too long to send as text
                // is kept in a file the message attaches, as the web chat
                // does; up to the limit it goes into the box, straight into
                // the conversation.
                if self.input.paste_overflows(&normalised) {
                    let pastes = crate::app::input_state::pastes_dir();
                    match crate::app::input_state::keep_pasted_text(&pastes, &normalised) {
                        Ok(attachment) => {
                            self.ui.push_toast(crate::ui::toast::Toast::info(format!(
                                "Pasted text attached as {} (over {} KB)",
                                attachment.display_name(),
                                sven_vocab::message::MAX_MESSAGE_BYTES / 1024
                            )));
                            self.input.attachments.push(attachment);
                        }
                        Err(e) => self.ui.push_toast(crate::ui::toast::Toast::error(format!(
                            "Could not keep the pasted text as a file in {}: {e}",
                            pastes.display()
                        ))),
                    }
                    return false;
                }

                // ── Per-line path / image detection ───────────────────────────
                // Only image files (png, jpg, etc.) are attached as context
                // objects; all other paths (directories, code files, text files)
                // are inserted inline so the model sees them as plain text and
                // the user can edit them freely.
                //
                // Multi-line pastes are checked line by line.  A line that
                // resolves as an image becomes an attachment (consumed, not
                // inserted).  Every other line - including resolved non-image
                // paths - is inserted into the buffer as-is.
                let lines: Vec<&str> = normalised.split('\n').collect();
                let single_line = lines.len() == 1;
                let mut any_inserted = false;
                for (idx, line) in lines.iter().enumerate() {
                    let candidate = line.trim();
                    if let Some(path_buf) = Self::resolve_paste_path(candidate) {
                        if is_image_path(&path_buf) {
                            self.input.attachments.push(InputAttachment::new(path_buf));
                            // Don't insert image paths into the buffer.
                            continue;
                        }
                        // Non-image path: insert as inline text.
                    }
                    // Insert the line text.  Add a newline between lines (but
                    // not after the final segment of a multi-line paste).
                    if any_inserted || (!single_line && idx > 0) {
                        self.input.buffer.insert(self.input.cursor, '\n');
                        self.input.cursor += 1;
                    }
                    for ch in line.chars() {
                        self.input.buffer.insert(self.input.cursor, ch);
                        self.input.cursor += ch.len_utf8();
                    }
                    any_inserted = true;
                }
                if self.should_show_completion() {
                    self.update_completion_overlay();
                }
                false
            }

            _ => false,
        }
    }

    // ── Mouse routing ─────────────────────────────────────────────────────────

    /// Translate a raw [`MouseEvent`] into a logical [`Action`].
    ///
    /// This function is **read-only** - it never mutates `App` state.  All
    /// mutations happen in `dispatch` once the action is returned.
    ///
    /// The border-resize drag and overlay scroll are handled before this is
    /// called, so those events never reach here.
    fn mouse_to_action(&self, mouse: MouseEvent) -> Option<Action> {
        let area = hit_test(
            &self.layout,
            mouse.column,
            mouse.row,
            self.chat.scroll_offset,
            self.queue.messages.len(),
        );

        match (mouse.kind, area) {
            // ── Input pane ────────────────────────────────────────────────────
            (MouseEventKind::Down(MouseButton::Left), HitArea::InputPane) => {
                Some(Action::FocusInput)
            }
            (MouseEventKind::ScrollUp, HitArea::InputPane) => Some(Action::InputScrollUp),
            (MouseEventKind::ScrollDown, HitArea::InputPane) => Some(Action::InputScrollDown),
            // The wheel over a result's box scrolls the box (TBX-2).
            (
                kind @ (MouseEventKind::ScrollUp | MouseEventKind::ScrollDown),
                HitArea::ChatContent { abs_line, .. },
            ) if self.nvim.bridge.is_none() && self.chat.result_box_at(abs_line).is_some() => {
                Some(Action::ResultWheel {
                    abs_line,
                    down: kind == MouseEventKind::ScrollDown,
                })
            }
            (MouseEventKind::ScrollUp, _) if self.nvim.bridge.is_some() => {
                Some(Action::NvimScrollUp)
            }
            (MouseEventKind::ScrollDown, _) if self.nvim.bridge.is_some() => {
                Some(Action::NvimScrollDown)
            }
            (MouseEventKind::ScrollUp, _) => Some(Action::ScrollUp),
            (MouseEventKind::ScrollDown, _) => Some(Action::ScrollDown),

            // ── Interactions that require ratatui (nvim disabled) ─────────────
            (MouseEventKind::Down(MouseButton::Left), HitArea::QueueItem { index })
                if self.nvim.disabled =>
            {
                Some(Action::QueueClick { index })
            }

            (
                MouseEventKind::Down(MouseButton::Left),
                HitArea::ChatContent {
                    abs_line,
                    inner_col,
                },
            ) if self.nvim.disabled => {
                // Only handle plain clicks; modifier+click (e.g. Ctrl+Click to open
                // a link in the parent terminal) must not collapse/expand the message.
                use crossterm::event::KeyModifiers;
                if mouse.modifiers != KeyModifiers::NONE {
                    None
                } else {
                    Some(Action::ChatContentClick {
                        abs_line,
                        inner_col,
                    })
                }
            }

            // Clicks outside chat content clear any active selection.
            (MouseEventKind::Down(MouseButton::Left), _) if self.nvim.disabled => {
                Some(Action::SelectionClear)
            }

            // ── Selection drag ────────────────────────────────────────────────
            // Drag always clamps to the chat content area regardless of where
            // the pointer currently is, so we compute abs_line directly here
            // instead of relying on hit_test's area.
            (MouseEventKind::Drag(MouseButton::Left), _)
                if self.nvim.disabled && self.chat.selection_anchor.is_some() =>
            {
                let cp = self.layout.chat_pane;
                let content_top = cp.y + 1;
                let content_bottom = content_top + cp.height.saturating_sub(2);
                let clamped = mouse
                    .row
                    .clamp(content_top, content_bottom.saturating_sub(1));
                let abs_line = (clamped - content_top) as usize + self.chat.scroll_offset;
                let abs_line = abs_line.min(self.chat.lines.len().saturating_sub(1));
                let inner_col = mouse
                    .column
                    .saturating_sub(cp.x)
                    .min(cp.width.saturating_sub(1));
                Some(Action::SelectionExtend {
                    abs_line,
                    inner_col,
                    mouse_row: mouse.row,
                })
            }

            // ── Selection release ─────────────────────────────────────────────
            (MouseEventKind::Up(MouseButton::Left), _)
                if self.nvim.disabled && self.chat.is_selecting =>
            {
                Some(Action::SelectionFinish)
            }

            _ => None,
        }
    }

    // ── Paste path resolution ─────────────────────────────────────────────────

    /// Try to resolve a paste candidate to an existing filesystem path.
    ///
    /// Handles the following forms (all are tried in order):
    /// - `file:///absolute/path`  (e.g. from file managers)
    /// - `"quoted/path"` or `'quoted/path'`
    /// - `~/relative`
    /// - `./relative`
    /// - absolute paths
    /// - bare filenames / relative paths (resolved against cwd)
    ///
    /// Returns `Some(PathBuf)` only when the resolved path actually **exists**
    /// on the filesystem.
    fn resolve_paste_path(candidate: &str) -> Option<std::path::PathBuf> {
        // Strip file:// URI prefix.
        let s = if let Some(rest) = candidate.strip_prefix("file://") {
            rest
        } else {
            candidate
        };

        // Strip surrounding quotes (single or double).
        let s = s
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
            .unwrap_or(s);

        // Expand leading `~/` → $HOME/.
        let path_buf: std::path::PathBuf = if let Some(rest) = s.strip_prefix("~/") {
            if let Ok(home) = std::env::var("HOME") {
                std::path::PathBuf::from(format!("{home}/{rest}"))
            } else {
                std::path::PathBuf::from(s)
            }
        } else {
            std::path::PathBuf::from(s)
        };

        if path_buf.exists() {
            return Some(path_buf);
        }

        // Try resolving a relative path against the current working directory.
        if path_buf.is_relative() {
            if let Ok(cwd) = std::env::current_dir() {
                let abs = cwd.join(&path_buf);
                if abs.exists() {
                    return Some(abs);
                }
            }
        }

        None
    }

    // ── Question modal key handling ───────────────────────────────────────────

    pub(crate) fn handle_modal_key(&mut self, k: crossterm::event::KeyEvent) -> bool {
        let writing = match &self.ui.question_modal {
            Some(m) => m.other_selected,
            None => return false,
        };
        let scope = if writing {
            Scope::QuestionText
        } else {
            Scope::Question
        };
        let Some(action) = self.overlay_key(&k, scope) else {
            return false;
        };
        let Some(modal) = &mut self.ui.question_modal else {
            return false;
        };
        if writing {
            match action {
                Action::ModalCancel => modal.cancel_other_edit(),
                Action::ModalConfirm => modal.deactivate_other(),
                Action::InputChar(c) => {
                    modal.other_input.insert(modal.other_cursor, c);
                    modal.other_cursor += c.len_utf8();
                }
                Action::InputBackspace if modal.other_cursor > 0 => {
                    let prev = prev_char_boundary(&modal.other_input, modal.other_cursor);
                    modal.other_input.remove(prev);
                    modal.other_cursor = prev;
                }
                Action::InputDelete if modal.other_cursor < modal.other_input.len() => {
                    modal.other_input.remove(modal.other_cursor);
                }
                Action::InputMoveCursorLeft if modal.other_cursor > 0 => {
                    modal.other_cursor = prev_char_boundary(&modal.other_input, modal.other_cursor);
                }
                Action::InputMoveCursorRight if modal.other_cursor < modal.other_input.len() => {
                    let ch = modal.other_input[modal.other_cursor..]
                        .chars()
                        .next()
                        .map_or(1, char::len_utf8);
                    modal.other_cursor += ch;
                }
                Action::InputMoveLineStart => modal.other_cursor = 0,
                Action::InputMoveLineEnd => modal.other_cursor = modal.other_input.len(),
                _ => {}
            }
            return false;
        }
        match action {
            Action::ModalCancel => {
                if let Some(modal) = self.ui.question_modal.take() {
                    modal.cancel();
                }
            }
            Action::ModalConfirm => {
                let n_opts = modal
                    .questions
                    .get(modal.current_q)
                    .map_or(0, |q| q.options.len());
                if modal.focused_option == n_opts && !modal.other_has_text() {
                    modal.activate_other();
                } else {
                    if modal.focused_option < n_opts && modal.selected_options.is_empty() {
                        modal.toggle_option(modal.focused_option);
                    }
                    if modal.submit() {
                        if let Some(modal) = self.ui.question_modal.take() {
                            modal.finish();
                        }
                    }
                }
            }
            Action::ModalUp => {
                if modal.focused_option == 0 {
                    modal.go_back();
                } else {
                    modal.focus_prev();
                }
            }
            Action::ModalDown => modal.focus_next(),
            // A question with a link: accepting it opens the page.
            Action::ModalAccept if modal.offers_accept() => {
                if modal.accept_link() {
                    if let Some(modal) = self.ui.question_modal.take() {
                        modal.finish();
                    }
                }
            }
            Action::ModalSelect => modal.select_focused(),
            Action::ChooseOption(n) if modal.current_q < modal.questions.len() => {
                let option_idx = usize::from(n) - 1;
                let q = &modal.questions[modal.current_q];
                if option_idx == q.options.len() {
                    modal.activate_other();
                } else if option_idx < q.options.len() {
                    modal.toggle_option(option_idx);
                }
            }
            _ => {}
        }
        false
    }

    // ── Confirm-modal key handling ────────────────────────────────────────────

    pub(crate) async fn handle_confirm_modal_key(&mut self, k: crossterm::event::KeyEvent) -> bool {
        use crate::overlay::confirm::ConfirmedAction;

        let Some(action) = self.overlay_key(&k, Scope::Confirm) else {
            return false;
        };
        match action {
            Action::ModalCancel => {
                self.ui.confirm_modal = None;
            }
            Action::ModalToggle => {
                if let Some(modal) = &mut self.ui.confirm_modal {
                    modal.focus_next();
                }
            }
            Action::ModalConfirm => {
                if let Some(modal) = self.ui.confirm_modal.take() {
                    if modal.focused_button != 0 || !modal.has_action() {
                        return false;
                    }
                    if let Some(action) = modal.action {
                        match action {
                            ConfirmedAction::RemoveSegment(seg_idx) => {
                                let saved = self.chat.focus;
                                self.chat.focus_segment(seg_idx);
                                self.dispatch(Action::RemoveChatSegment).await;
                                if self.chat.focus.is_some() {
                                    self.chat.focus = saved;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        false
    }

    /// What a key press lands on now: the pane in focus and the modes in
    /// force.
    pub(crate) fn key_context(&self) -> KeyContext {
        KeyContext {
            pane: match self.ui.focus {
                FocusPane::Input => Scope::Input,
                FocusPane::Queue => Scope::Queue,
                _ if self.chat.in_box.is_some() => Scope::Result,
                _ => Scope::Chat,
            },
            searching: self.ui.search.active,
            editing: self.edit.message_index.is_some() || self.edit.queue_index.is_some(),
            completing: self.ui.completion.is_some(),
            overlay: None,
        }
    }

    /// The action a key raises in the overlay `scope`, through the key map.
    pub(crate) fn overlay_key(
        &mut self,
        k: &crossterm::event::KeyEvent,
        scope: Scope,
    ) -> Option<Action> {
        let context = KeyContext {
            overlay: Some(scope),
            ..self.key_context()
        };
        self.keymap
            .press(&context, &mut self.ui.pending_keys, Chord::of(k))
    }
}
