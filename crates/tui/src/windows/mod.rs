// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements pure, testable window-system cores for terminal tools for its clients. If your team needs expertise in terminal user interface architecture then you can procure our services by sending an email to info@swedishembedded.com.

//! The pure core of the terminal window system (SL-SPEC-012, stage W1).
//!
//! - `tree`: splits, shares, panes, and the commands on them (WIN-2, WIN-6,
//!   WIN-7, WIN-12), always in normal form.
//! - `solve`: tree, area and minimum sizes to rectangles, chrome included
//!   (WIN-3).
//! - `fold`: the one-stack drawing of a tab that does not fit (FOLD-1..5).
//! - `focus`: focus by direction from solved rectangles (FOC-2).
//! - `resize`: move the border between a pane and its neighbour (WIN-9).
//!
//! None of these knows the terminal, a view kind or the application
//! (WIN-5): identities and minimum sizes are plain values.

// Nothing here waits for a file, a program or a blocking receive
// (SL-SPEC-012 RSP-5, `clippy.toml`).
#![deny(clippy::disallowed_methods)]

pub(crate) mod chrome;
pub(crate) mod files;
pub(crate) mod layout;
pub(crate) mod menu;
pub(crate) mod registry;
pub(crate) mod selection;
pub(crate) mod tab;
pub(crate) mod tabs;
pub(crate) mod view;

mod focus;
mod fold;
mod resize;
mod solve;
mod tree;

#[cfg(test)]
mod property;

// Wired in W1 by the view registry; until then only the tests use these.
#[allow(unused_imports)]
pub use focus::neighbour;
#[allow(unused_imports)]
pub use fold::{fold, Folded};
#[allow(unused_imports)]
pub use resize::{resize, ResizeError};
#[allow(unused_imports)]
pub use solve::{min_size, solve, DoesNotFit, Layout};
#[allow(unused_imports)]
pub use tree::{Dir, Node, PaneId, Side, Tree, TreeError};
