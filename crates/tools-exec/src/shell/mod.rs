// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>

// SPDX-License-Identifier: Apache-2.0
//! Shell execution tool.
//!
//! `tool` is the tool itself; `capture` runs the command and streams its
//! output into an output buffer; `render` decides what of that output the
//! model sees. Commands start through `sven_process`, so a command's whole
//! process group ends with its call.

mod capture;
pub mod jobs;
mod jobs_tool;
mod render;
mod tool;
mod whole;

#[cfg(test)]
mod bounded_tests;
#[cfg(test)]
pub(crate) mod tests;

pub use jobs_tool::JobsTool;
pub use tool::{
    ShellTool, DEFAULT_CAPTURE_QUOTA_BYTES, DEFAULT_MAX_TIMEOUT_SECS, LAUNCHER_WITH_CONFINEMENT,
};
