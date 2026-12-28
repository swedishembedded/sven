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
    /// The view that shows over the chat, while one is open (SL-SPEC-012
    /// W1: one pane; panes come in W2).
    pub view: Option<Box<dyn crate::windows::view::View>>,
    /// Where the view was last drawn, for its mouse events.
    pub view_area: ratatui::layout::Rect,
    /// The keys of a sequence begun but not finished (`C-w`, `g`).
    pub pending_keys: Vec<crate::keymap::Chord>,
    /// Toast notifications (newest last). Cleaned up each frame.
    pub toasts: Vec<Toast>,
    /// The activity panel between the chat and the input.
    pub activity: crate::app::activity::ActivityPanelState,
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
            view: None,
            view_area: ratatui::layout::Rect::default(),
            toasts: Vec::new(),
            activity: Default::default(),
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
