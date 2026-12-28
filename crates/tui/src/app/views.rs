// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The full-screen views of SL-SPEC-004 section 9 take every key while one
//! is open, through the key map's scope of the view: the command palette,
//! the session library, the attention view, the work view and the changes
//! view, in that order when more than one is open.

use super::App;

impl App {
    /// A key while a view is open: `Some` with whether to quit when a view
    /// took it, `None` when no view is open.
    pub(crate) async fn view_key(&mut self, k: &crossterm::event::KeyEvent) -> Option<bool> {
        if self.ui.palette.is_some() {
            return Some(self.handle_palette_key(k).await);
        }
        self.shown_view_key(k).await
    }
}
