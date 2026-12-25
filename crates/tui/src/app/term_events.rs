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

    pub(crate) async fn handle_term_event(&mut self, event: Event) -> bool {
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

                if self.ui.palette.is_some() {
                    return self.handle_palette_key(&k).await;
                }
                if self.ui.question_modal.is_some() {
                    return self.handle_modal_key(k);
                }
                if self.ui.confirm_modal.is_some() {
                    return self.handle_confirm_modal_key(k).await;
                }
                if self.ui.inspector.is_some() {
                    return self.handle_inspector_key(k).await;
                }
                if self.ui.pager.is_some() {
                    return self.handle_pager_key(k).await;
                }

                let chord = Chord::of(&k);
                let in_search = self.ui.search.active;
                if self.ui.focus == FocusPane::Chat
                    && !self.ui.show_session_picker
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
                // ── Overlay intercepts: inspector and pager eat scroll wheel ──
                // These short-circuit before any pane routing.
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        if let Some(insp) = &mut self.ui.inspector {
                            insp.pager.scroll_up(3);
                            return false;
                        }
                        if let Some(pager) = &mut self.ui.pager {
                            pager.scroll_up(3);
                            return false;
                        }
                    }
                    MouseEventKind::ScrollDown => {
                        if let Some(insp) = &mut self.ui.inspector {
                            insp.pager.scroll_down(3);
                            return false;
                        }
                        if let Some(pager) = &mut self.ui.pager {
                            pager.scroll_down(3);
                            return false;
                        }
                    }
                    _ => {}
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
                if let Some(pager) = &mut self.ui.pager {
                    pager.set_lines(self.chat.lines.clone());
                }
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
        // Nothing to route while the pager is open (overlay scroll already
        // handled; everything else should be a no-op in pager mode).
        if self.ui.pager.is_some() {
            return None;
        }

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

            (MouseEventKind::Down(MouseButton::Left), HitArea::ActivityRow { row }) => {
                Some(Action::ActivityClick { row })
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
                FocusPane::Activity => Scope::Activity,
                _ => Scope::Chat,
            },
            searching: self.ui.search.active,
            editing: self.edit.message_index.is_some() || self.edit.queue_index.is_some(),
            completing: self.ui.completion.is_some(),
            picking: self.ui.show_session_picker,
            overlay: None,
        }
    }

    /// The action a key raises in the overlay `scope`, through the key map.
    fn overlay_key(&mut self, k: &crossterm::event::KeyEvent, scope: Scope) -> Option<Action> {
        let context = KeyContext {
            overlay: Some(scope),
            ..self.key_context()
        };
        self.keymap
            .press(&context, &mut self.ui.pending_keys, Chord::of(k))
    }

    /// A key while the command palette is open: it filters, moves or runs.
    async fn handle_palette_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let Some(action) = self.overlay_key(k, Scope::Palette) else {
            return false;
        };
        match self.palette_action(action) {
            Some(crate::app::palette::PaletteRun::Action(action)) => self.dispatch(action).await,
            Some(crate::app::palette::PaletteRun::Command(command)) => {
                self.ui.focus = FocusPane::Input;
                self.input.buffer = command;
                self.input.cursor = self.input.buffer.len();
                false
            }
            _ => false,
        }
    }

    /// A key in the search bar over the pager or the inspector.
    async fn search_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let context = KeyContext {
            searching: true,
            editing: false,
            completing: false,
            picking: false,
            ..self.key_context()
        };
        match self
            .keymap
            .press(&context, &mut self.ui.pending_keys, Chord::of(k))
        {
            Some(action) => self.dispatch(action).await,
            None => false,
        }
    }

    // ── Pager key handling ────────────────────────────────────────────────────

    pub(crate) async fn handle_pager_key(&mut self, k: crossterm::event::KeyEvent) -> bool {
        use crate::pager::PagerAction;

        if self.ui.search.active {
            return self.search_key(&k).await;
        }

        let Some(action) = self.overlay_key(&k, Scope::Pager) else {
            return false;
        };
        let pager = match &mut self.ui.pager {
            Some(p) => p,
            None => return false,
        };

        match pager.apply(&action) {
            PagerAction::Close => {
                self.ui.pager = None;
            }
            PagerAction::OpenSearch | PagerAction::OpenSearchBackward => {
                self.ui.search.query.clear();
                self.ui.search.current = 0;
                self.ui.search.update_matches(&self.chat.lines);
                self.ui.search.active = true;
            }
            PagerAction::SearchNext => {
                if !self.ui.search.matches.is_empty() {
                    self.ui.search.current =
                        (self.ui.search.current + 1) % self.ui.search.matches.len();
                    if let Some(line) = self.ui.search.current_line() {
                        if let Some(pager) = &mut self.ui.pager {
                            pager.scroll_to_line(line);
                        }
                    }
                }
            }
            PagerAction::SearchPrev => {
                if !self.ui.search.matches.is_empty() {
                    self.ui.search.current = self
                        .ui
                        .search
                        .current
                        .checked_sub(1)
                        .unwrap_or(self.ui.search.matches.len() - 1);
                    if let Some(line) = self.ui.search.current_line() {
                        if let Some(pager) = &mut self.ui.pager {
                            pager.scroll_to_line(line);
                        }
                    }
                }
            }
            PagerAction::Copy(text) => {
                crate::app::chat_ops::osc52_copy(&text);
                self.ui.push_toast(crate::ui::toast::Toast::success(
                    "Copied the link to the clipboard",
                ));
            }
            PagerAction::Handled => {}
        }
        false
    }

    /// Handle a key event while the inspector overlay is open.
    ///
    /// The inspector pager uses the same search state as the main pager but
    /// scopes matches to the inspector's own lines.
    pub(crate) async fn handle_inspector_key(&mut self, k: crossterm::event::KeyEvent) -> bool {
        use crate::pager::PagerAction;

        if self.ui.search.active {
            return self.search_key(&k).await;
        }

        let Some(action) = self.overlay_key(&k, Scope::Pager) else {
            return false;
        };
        let inspector = match &mut self.ui.inspector {
            Some(i) => i,
            None => return false,
        };

        match inspector.pager.apply(&action) {
            // An inspector page has nothing to copy.
            PagerAction::Copy(_) => {}
            PagerAction::Close => {
                self.ui.inspector = None;
                self.ui.search.active = false;
            }
            PagerAction::OpenSearch => {
                self.ui.search.query.clear();
                self.ui.search.current = 0;
                let lines = inspector.pager.cloned_lines();
                self.ui.search.update_matches(&lines);
                // Jump to first match immediately.
                if let Some(line) = self.ui.search.current_line() {
                    if let Some(insp) = &mut self.ui.inspector {
                        insp.pager.scroll_to_line(line);
                    }
                }
                self.ui.search.active = true;
            }
            PagerAction::OpenSearchBackward => {
                self.ui.search.query.clear();
                self.ui.search.current = 0;
                let lines = inspector.pager.cloned_lines();
                self.ui.search.update_matches(&lines);
                // Start from the last match for backward search.
                if !self.ui.search.matches.is_empty() {
                    self.ui.search.current = self.ui.search.matches.len() - 1;
                    if let Some(line) = self.ui.search.current_line() {
                        if let Some(insp) = &mut self.ui.inspector {
                            insp.pager.scroll_to_line(line);
                        }
                    }
                }
                self.ui.search.active = true;
            }
            PagerAction::SearchNext => {
                if !self.ui.search.matches.is_empty() {
                    self.ui.search.current =
                        (self.ui.search.current + 1) % self.ui.search.matches.len();
                    if let Some(line) = self.ui.search.current_line() {
                        if let Some(inspector) = &mut self.ui.inspector {
                            inspector.pager.scroll_to_line(line);
                        }
                    }
                }
            }
            PagerAction::SearchPrev => {
                if !self.ui.search.matches.is_empty() {
                    self.ui.search.current = self
                        .ui
                        .search
                        .current
                        .checked_sub(1)
                        .unwrap_or(self.ui.search.matches.len() - 1);
                    if let Some(line) = self.ui.search.current_line() {
                        if let Some(inspector) = &mut self.ui.inspector {
                            inspector.pager.scroll_to_line(line);
                        }
                    }
                }
            }
            PagerAction::Handled => {}
        }
        false
    }
}
