// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Information-gathering tools: internet fetch/search (`web_fetch`,
//! `web_search`) and read-only codebase diagnostics: `grep`, which searches in
//! this process on ripgrep's libraries, and `read_lints`, which runs
//! `cargo check`, `tsc` or `ruff`.
//!
//! None of these tools references another beyond the kernel-tier `Tool`
//! vocabulary; they are grouped as stateless, read-only information
//! gathering that never modifies the agent itself.
mod client;
mod config;
pub mod grep;
pub mod http_request;
mod provenance;
pub mod read_lints;
pub mod web_fetch;
pub mod web_search;

pub use config::{LintsConfig, SearchProvider, WebConfig, WebSearchConfig};
pub use grep::GrepTool;
pub use http_request::HttpRequestTool;
pub use read_lints::ReadLintsTool;
pub use web_fetch::WebFetchTool;
pub use web_search::{SearchBackend, SvenEndpoint, WebSearchTool};
