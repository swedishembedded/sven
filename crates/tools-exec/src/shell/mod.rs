// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>

// SPDX-License-Identifier: Apache-2.0
//! Shell execution tool.
//!
//! `tool` is the tool itself; `capture` runs the command and streams its
//! output into an output buffer; `render` decides what of that output the
//! model sees; `kill_group` ends a command's whole process group.

mod capture;
pub mod jobs;
mod jobs_tool;
#[cfg(unix)]
pub(crate) mod kill_group;
mod render;
mod tool;

#[cfg(test)]
mod bounded_tests;
#[cfg(test)]
pub(crate) mod tests;

pub use jobs_tool::JobsTool;
pub use tool::{
    ShellTool, DEFAULT_CAPTURE_QUOTA_BYTES, DEFAULT_MAX_TIMEOUT_SECS, LAUNCHER_WITH_CONFINEMENT,
};
