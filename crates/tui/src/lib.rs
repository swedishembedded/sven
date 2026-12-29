// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0

// The methods of `clippy.toml` are refused only where the drawing task
// runs: the window system and the views deny them (SL-SPEC-012 RSP-5).
#![allow(clippy::disallowed_methods)]

mod agent;
mod app;
mod chat;
mod commands;
mod file_diff;
mod input;
mod input_wrap;
mod keymap;
mod keys;
mod layout;
mod markdown;
mod mcp_add;
mod overlay;
mod pager;
mod state;
mod submit;
mod theme;
mod ui;
mod views;
mod voice;
mod width_utils;
// The tree, the solver and the fold are used by the panes of W2, and the
// registry's places and shares with them (SL-SPEC-012).
#[allow(dead_code)]
mod windows;

pub use app::attach_service::{
    AttachService, ServiceChoice, ServiceChoices, ServiceContent, SharedAttachService,
};
pub use app::elsewhere::FromElsewhere;
pub use app::restore::WindowsStart;
pub use app::service_conversations::{
    ServiceConversation, ServiceConversations, ServicePlace, SharedServiceConversations,
    SERVER_ORIGIN,
};
pub use app::window_state::{WindowState, WindowStore};
pub use app::{AgentTask, App, AppOptions, ModelDirective, QueuedMessage};

/// The key reference page (`docs/reference/keys.md`), rendered from the one
/// key map.
#[must_use]
pub fn key_reference() -> String {
    keymap::reference()
}
pub use chat::segment::ChatSegment;
// Re-export sven-frontend types for downstream crates that depend on sven-tui.
pub use sven_frontend::{AgentRequest, FrontendOptions, SessionMeta};
