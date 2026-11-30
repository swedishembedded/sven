// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! UI overlay, focus state, and ephemeral notification toasts.

use std::time::Instant;

use ratatui::style::Color;

use sven_machines::PeerInfo;

use crate::{
    chat::search::SearchState,
    overlay::{completion::CompletionOverlay, confirm::ConfirmModal, question::QuestionModal},
    pager::PagerOverlay,
    ui::{session_picker::SessionPickerState, InspectorOverlay},
};

// ── FocusPane ─────────────────────────────────────────────────────────────────

/// Which pane currently holds keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Chat,
    Input,
    /// The compact queue panel shown above the input when there are pending messages.
    Queue,
    /// The activity panel listing the session's subagents (`Ctrl+w a`).
    Activity,
}

// ── Toast ─────────────────────────────────────────────────────────────────────

/// A brief notification shown in the bottom-right corner.
pub struct Toast {
    pub message: String,
    pub color: Color,
    pub born: Instant,
    /// How long it stays up.
    pub lifetime: std::time::Duration,
}

#[allow(dead_code)]
impl Toast {
    /// How long a notice is visible before it disappears.
    pub const LIFETIME: std::time::Duration = std::time::Duration::from_secs(3);
    /// Errors carry detail worth reading, so they stay up longer.
    pub const ERROR_LIFETIME: std::time::Duration = std::time::Duration::from_secs(10);

    pub fn new(message: impl Into<String>, color: Color) -> Self {
        Self {
            message: message.into(),
            color,
            born: Instant::now(),
            lifetime: Self::LIFETIME,
        }
    }

    pub fn info(message: impl Into<String>) -> Self {
        Self::new(message, Color::Cyan)
    }

    pub fn success(message: impl Into<String>) -> Self {
        Self::new(message, Color::Green)
    }

    pub fn warning(message: impl Into<String>) -> Self {
        Self::new(message, Color::Yellow)
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            lifetime: Self::ERROR_LIFETIME,
            ..Self::new(message, Color::Red)
        }
    }

    pub fn is_expired(&self) -> bool {
        self.born.elapsed() > self.lifetime
    }
}

// ── UiState ───────────────────────────────────────────────────────────────────

/// All UI overlay / modal / focus state.
pub(crate) struct UiState {
    pub focus: FocusPane,
    pub show_help: bool,
    pub search: SearchState,
    pub pager: Option<PagerOverlay>,
    /// Full-screen inspector overlay for skills, subagents, peers, or context.
    pub inspector: Option<InspectorOverlay>,
    pub completion: Option<CompletionOverlay>,
    pub question_modal: Option<QuestionModal>,
    pub confirm_modal: Option<ConfirmModal>,
    /// True after the first key of a Ctrl+w nav chord has been received.
    pub pending_nav: bool,
    /// Toast notifications (newest last). Cleaned up each frame.
    pub toasts: Vec<Toast>,
    /// The activity panel between the chat and the input.
    pub activity: crate::app::activity::ActivityPanelState,
    /// List of connected peers (populated when in P2P mode with delegation).
    pub peers: Vec<PeerInfo>,
    /// Selected index in the peers list.
    pub peers_selected: usize,
    /// Session picker overlay (shown when `show_session_picker` is true),
    /// opened by `/resume`.
    pub show_session_picker: bool,
    /// Sessions listed in the picker (most recent first).
    pub session_picker_entries: Vec<sven_session_store::UnifiedSessionEntry>,
    /// Selection state for the session picker list.
    pub session_picker_state: SessionPickerState,
}

#[allow(dead_code)]
impl UiState {
    pub fn new() -> Self {
        Self {
            focus: FocusPane::Input,
            show_help: false,
            search: SearchState::default(),
            pager: None,
            inspector: None,
            completion: None,
            question_modal: None,
            confirm_modal: None,
            pending_nav: false,
            toasts: Vec::new(),
            activity: Default::default(),
            peers: Vec::new(),
            peers_selected: 0,
            show_session_picker: false,
            session_picker_entries: Vec::new(),
            session_picker_state: SessionPickerState::default(),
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

    /// Move selection down in the session picker.
    pub fn session_picker_next(&mut self) {
        let len = self.session_picker_entries.len();
        self.session_picker_state.select_next(len);
    }

    /// Move selection up in the session picker.
    pub fn session_picker_prev(&mut self) {
        let len = self.session_picker_entries.len();
        self.session_picker_state.select_prev(len);
    }

    /// Return the entry currently selected in the session picker.
    pub fn session_picker_selected(&self) -> Option<&sven_session_store::UnifiedSessionEntry> {
        self.session_picker_state
            .selected(&self.session_picker_entries)
    }
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_stays_up_long_enough_to_read_after_a_notice_has_gone() {
        let five_seconds_ago = Instant::now() - std::time::Duration::from_secs(5);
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
