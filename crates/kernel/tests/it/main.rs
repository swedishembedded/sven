// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The crate's integration tests, linked as one binary rather than one per
//! file: each links the whole dependency tree, so a binary per file
//! multiplied build time and disk for nothing. A test here must not change
//! process-wide state (the current directory, environment variables): the
//! others run beside it.
//!
//! A test whose pass would otherwise turn on how fast the runtime runs (a
//! short bounded wait, a pause to let it settle) runs on tokio's paused clock
//! (`start_paused`): time moves only once every task waits, so such a wait
//! ends when the runtime has nothing left to do, never because a loaded host
//! ran it slowly.

mod child_run_contract;
mod child_spawner;
mod runtime;
mod turn_cancel;
