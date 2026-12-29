// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements one consistent view of agent work across
// terminals, browsers and editors for its clients. If your team needs
// expertise in event-sourced agent interfaces then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The one interpretation of a conversation that every surface draws
//! (ADR 0011).
//!
//! A surface feeds a [`Model`] the journal entries and the live frames of a
//! conversation and draws its [`Snapshot`]. It asks the model, not its own
//! code, what to show and what a person can do:
//!
//! * [`mod@summary`]: the one-line state of the conversation;
//! * [`mod@entities`]: the typed objects to show as cards;
//! * [`changed_files`]: the files the conversation changed, and which the
//!   person reviewed;
//! * [`work_tree`]: the runs, steps, attempts, gates and agents as a tree;
//! * [`loop_pane`]: the loop pane: header, rows, values and menu;
//! * [`available_actions`]: what a person can do now, and why not;
//! * [`resolve_destination`]: where a composed message goes.
//!
//! Every function is pure and deterministic, so the terminal, a browser and
//! an editor that use this crate (natively or through its WebAssembly build)
//! show the same state for the same record.

pub mod actions;
pub mod block;
pub mod changes;
pub mod describe;
pub mod entities;
pub mod frame;
pub mod model;
pub mod pane;
pub mod snapshot;
pub mod summary;
pub mod work;
pub mod yaml;

pub use actions::{
    available_actions, resolve_destination, Action, Availability, Capabilities, Destination,
    Selection,
};
pub use block::loop_block;
pub use changes::{changed_files, ChangedFile};
pub use entities::{entities, Entity, EntityKind};
pub use frame::{Frame, PartTracker};
pub use model::{Model, Source};
pub use pane::{loop_pane, LoopPane, LoopState, PaneRow, RowState};
pub use snapshot::Snapshot;
pub use summary::{summary, Summary};
pub use work::{attention_detail, work_tree, WorkKind, WorkRow};
pub use yaml::{fill_values, loop_yaml, template_fills};
