// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
mod agent;
mod app;
mod chat;
mod commands;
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
mod voice;
mod width_utils;
// The pure core of the window system (SL-SPEC-012 W1); the view registry
// and the panes of W2 use it.
#[allow(dead_code)]
mod windows;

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
