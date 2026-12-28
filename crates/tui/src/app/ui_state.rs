// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! UI overlay and modal state, the pane in focus and the toasts on screen.

use sven_machines::PeerInfo;

use crate::ui::{toast::Toast, FocusPane};
use crate::{
    chat::search::SearchState,
    overlay::{completion::CompletionOverlay, confirm::ConfirmModal, question::QuestionModal},
};

// ── UiState ───────────────────────────────────────────────────────────────────

/// All UI overlay / modal / focus state.
pub(crate) struct UiState {
    pub focus: FocusPane,
    pub show_help: bool,
    pub search: SearchState,
    pub completion: Option<CompletionOverlay>,
    pub question_modal: Option<QuestionModal>,
    pub confirm_modal: Option<ConfirmModal>,
    /// The command palette, while it is open.
    pub palette: Option<crate::app::palette::PaletteState>,
    /// Where the tab's panes were last drawn: where a new pane is placed
    /// and a border moves.
    pub tab_area: ratatui::layout::Rect,
    /// The whole screen as last drawn: where the tab line is.
    pub screen_area: ratatui::layout::Rect,
    /// The resize mode of the pane in focus is on (SL-SPEC-012 WIN-9a).
    pub resizing: bool,
    /// The selection in a pane that is not the chat (SL-SPEC-012 14.3).
    pub selection: Option<crate::windows::selection::Selection>,
    /// Lines to scroll the selection's text area on each tick while the
    /// pointer is held beyond its edge (SLC-2); none otherwise.
    pub selection_edge: Option<i32>,
    /// The last press in a text area: a press soon after it at the same
    /// place selects a word, a third the line (SLC-3).
    pub last_press: Option<crate::windows::selection::Press>,
    /// The chat entry the last click expanded or collapsed: a second click soon after is the start of a double click
    /// and puts it back, so the text under the pointer stays where it was.
    pub last_click_toggle: Option<crate::app::chat_state::ChatFocus>,
    /// The border between panes a press took, until the release (MOU-3).
    pub border_drag: Option<crate::app::borders::BorderDrag>,
    /// The open menu (SL-SPEC-012 section 14.5).
    pub menu: Option<crate::windows::menu::Menu>,
    /// The open prompt: a line the person writes (LAY-7).
    pub prompt: Option<crate::app::prompt::Prompt>,
    /// The open file dialog and what it is for (SL-SPEC-012 14.8).
    pub files: Option<(
        crate::windows::files::FileDialog,
        crate::app::file_dialog::DialogFor,
    )>,
    /// The folder last used in this session, by purpose (FDL-1).
    pub file_folders: std::collections::HashMap<&'static str, std::path::PathBuf>,
    /// The listings the file dialog asked for so far.
    pub file_requests: u64,
    /// The generation of the reading of a message's items of the service,
    /// while it runs; the message is sent when it ends (ATT-5).
    pub reading_references: Option<u64>,
    /// The chat pane whose cursor and scroll the chat's own state holds:
    /// the one in use of those that show the conversation in use (WIN-6).
    pub chat_owner: Option<crate::windows::PaneId>,
    /// Where every other chat pane of that conversation was left (WIN-6).
    pub chat_positions:
        std::collections::HashMap<crate::windows::PaneId, crate::app::chats::ChatPosition>,
    /// The open attachment picker (ATT-1).
    pub attach: Option<crate::app::attach_picker::AttachPicker>,
    /// The keys of a sequence begun but not finished (`C-w`, `g`).
    pub pending_keys: Vec<crate::keymap::Chord>,
    /// Toast notifications (newest last). Cleaned up each frame.
    pub toasts: Vec<Toast>,
    /// List of connected peers (populated when in P2P mode with delegation).
    pub peers: Vec<PeerInfo>,
    /// Selected index in the peers list.
    pub peers_selected: usize,
}

#[allow(dead_code)]
impl UiState {
    pub fn new() -> Self {
        Self {
            focus: FocusPane::Input,
            show_help: false,
            search: SearchState::default(),
            completion: None,
            question_modal: None,
            confirm_modal: None,
            pending_keys: Vec::new(),
            palette: None,
            tab_area: ratatui::layout::Rect::new(0, 1, 80, 23),
            screen_area: ratatui::layout::Rect::new(0, 0, 80, 24),
            resizing: false,
            selection: None,
            selection_edge: None,
            last_press: None,
            last_click_toggle: None,
            border_drag: None,
            menu: None,
            prompt: None,
            files: None,
            file_folders: std::collections::HashMap::new(),
            file_requests: 0,
            reading_references: None,
            chat_owner: None,
            chat_positions: std::collections::HashMap::new(),
            attach: None,
            toasts: Vec::new(),
            peers: Vec::new(),
            peers_selected: 0,
        }
    }

    /// Push a toast notification.
    pub fn push_toast(&mut self, toast: Toast) {
        // Limit the stack to 5 visible toasts; drop the oldest when full.
        if self.toasts.len() >= 5 {
            self.toasts.remove(0);
        }
        self.toasts.push(toast);
    }

    /// Remove expired toasts.  Call once per frame to keep the list lean.
    pub fn prune_toasts(&mut self) {
        self.toasts.retain(|t| !t.is_expired());
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_stays_up_long_enough_to_read_after_a_notice_has_gone() {
        let five_seconds_ago = std::time::Instant::now() - std::time::Duration::from_secs(5);
        let mut info = Toast::info("Copied");
        let mut error = Toast::error("MCP 'github': HTTP 403 ...");
        info.born = five_seconds_ago;
        error.born = five_seconds_ago;
        assert!(info.is_expired());
        assert!(!error.is_expired());
    }

    // ── push_toast / prune_toasts ─────────────────────────────────────────────

    #[test]
    fn push_toast_caps_at_five() {
        let mut ui = UiState::new();
        for i in 0..7 {
            ui.push_toast(Toast::info(format!("msg {i}")));
        }
        assert_eq!(ui.toasts.len(), 5);
        // The oldest two should have been dropped; the last one should be msg 6.
        assert_eq!(ui.toasts.last().unwrap().message, "msg 6");
    }
}
