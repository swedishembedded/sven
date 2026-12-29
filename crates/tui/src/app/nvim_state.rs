// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Embedded Neovim integration state.

use std::sync::Arc;

use sven_tui_nvim::NvimBridge;

/// State for the optional embedded Neovim process.
pub(crate) struct NvimState {
    /// The Neovim RPC bridge.  `None` when `disabled` is true or when startup
    /// failed.
    pub bridge: Option<Arc<tokio::sync::Mutex<NvimBridge>>>,
    /// Notified by Neovim when the buffer needs a ratatui redraw.
    pub flush_notify: Option<Arc<tokio::sync::Notify>>,
    /// Notified by Neovim when the user submits via `:w` / `<C-CR>`.
    pub submit_notify: Option<Arc<tokio::sync::Notify>>,
    /// Notified by Neovim when the user quits via `:q` / `:qa`.
    pub quit_notify: Option<Arc<tokio::sync::Notify>>,
    /// Neovim's screen as of its last flush: what a frame draws, read
    /// without the bridge's lock (SL-SPEC-012 RSP-4).
    pub screen: Option<tokio::sync::watch::Receiver<sven_tui_nvim::handler::Screen>>,
    /// The worker that carries out what Neovim is asked to do (RSP-3).
    pub ops: Option<tokio::sync::mpsc::Sender<crate::app::nvim_worker::NvimOp>>,
    /// Ops the worker's queue had no room for yet.
    pub outbox: crate::app::outbox::Outbox<crate::app::nvim_worker::NvimOp>,
    /// Messages whose text waits for the buffer to be read (`BufferRead::Send`).
    pub sending: std::collections::VecDeque<crate::app::QueuedMessage>,
    /// True when Neovim is disabled (`--no-nvim`).
    pub disabled: bool,
}

impl NvimState {
    pub fn new(disabled: bool) -> Self {
        Self {
            bridge: None,
            flush_notify: None,
            submit_notify: None,
            quit_notify: None,
            screen: None,
            ops: None,
            outbox: Default::default(),
            sending: Default::default(),
            disabled,
        }
    }
}
