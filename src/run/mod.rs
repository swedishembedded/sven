// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! One handler module per `sven` subcommand group (see `src/cli/` for the
//! matching clap grammar). `main.rs` parses [`crate::cli::Cli`] and dispatches
//! into these.

pub(crate) mod agent;
pub(crate) mod agent_dispatch;
#[cfg(unix)]
pub(crate) mod attach;
#[cfg(feature = "network")]
pub(crate) mod attach_items;
pub(crate) mod auth;
#[cfg(feature = "network")]
pub(crate) mod auth_json;
pub(crate) mod catalog;
pub(crate) mod chats;
pub(crate) mod ci;
pub(crate) mod config;
pub(crate) mod decisions;
#[cfg(feature = "document")]
pub(crate) mod document;
#[cfg(feature = "network")]
pub(crate) mod export;
#[cfg(feature = "tui")]
pub(crate) mod first_approval;
pub(crate) mod harness;
pub(crate) mod ledger;
pub(crate) mod logging;
pub(crate) mod media;
pub(crate) mod models;
pub(crate) mod oauth;
pub(crate) mod pipeline;
pub(crate) mod provider_doctor;
mod published;
pub(crate) mod questions;
#[cfg(feature = "network")]
pub(crate) mod recording;
#[cfg(feature = "network")]
pub(crate) mod remote;
#[cfg(feature = "network")]
pub(crate) mod remote_folder;
#[cfg(all(feature = "network", unix))]
pub(crate) mod remote_local;
pub(crate) mod replay;
mod replay_sample;
pub(crate) mod secret;
#[cfg(all(feature = "network", feature = "tui"))]
pub(crate) mod service_conversations;
#[cfg(feature = "network")]
pub(crate) mod share;
mod startup_failure;
pub(crate) mod task;
pub(crate) mod tool;
#[cfg(feature = "tui")]
pub(crate) mod tui;
pub(crate) use startup_failure::record as record_startup_failure;
pub(crate) use sven_ci::UsageError;
mod variant;

/// Waits for what the commands of the sessions that just ended wrote last to
/// be recorded: a moment, or as long as the disk takes for a long output.
pub(crate) fn finish_outputs() {
    sven_journal::finish_outputs(std::time::Duration::from_secs(10));
}

/// Ends the process with `code` after a run whose sessions are gone.
pub(crate) fn exit_after_run(code: i32) -> ! {
    finish_outputs();
    std::process::exit(code)
}
