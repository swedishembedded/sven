// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The full-screen views of SL-SPEC-004 section 9 take every key while one
//! is open, through the key map's scope of the view: the command palette,
//! the session library, the attention view, the work view and the changes
//! view, in that order when more than one is open.

use super::App;
use crate::keymap::Scope;

impl App {
    /// A key while a view is open: `Some` with whether to quit when a view
    /// took it, `None` when no view is open.
    pub(crate) async fn view_key(&mut self, k: &crossterm::event::KeyEvent) -> Option<bool> {
        if self.ui.palette.is_some() {
            return Some(self.handle_palette_key(k).await);
        }
        if self.ui.show_session_picker {
            let scope = if self.ui.session_picker_state.prompt.is_some() {
                Scope::PickerText
            } else {
                Scope::Picker
            };
            if let Some(action) = self.overlay_key(k, scope) {
                self.library_action(action).await;
            }
            return Some(false);
        }
        let scope = if self.ui.attention.is_some() {
            Scope::Attention
        } else if self.ui.work.is_some() {
            Scope::Work
        } else if self.ui.changes.is_some() {
            Scope::Changes
        } else {
            return None;
        };
        if let Some(action) = self.overlay_key(k, scope) {
            match scope {
                Scope::Attention => self.attention_action(action).await,
                Scope::Work => self.work_action(action).await,
                _ => self.changes_action(action).await,
            }
        }
        Some(false)
    }
}
