// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent systems that report
// their own defects for its clients. If your team needs expertise in
// diagnosable agent runtimes then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The `diagnostics` section: whether a conversation's flagged entries are
//! diagnosed, and what becomes of the report.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What becomes of a conversation's flagged entries.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticsMode {
    /// Nothing is diagnosed. The flags stay in the journal.
    #[default]
    Off,
    /// The conversation's own model diagnoses them while the conversation is
    /// idle, and the report and the submission it would make are kept beside
    /// the journal for the person to read and send. Nothing leaves the
    /// machine.
    Draft,
    /// As `draft`, and each new revision of the report is submitted through
    /// the embedding application's submitter. Without one it stays a draft.
    Automatic,
}

/// `diagnostics`. An embedding application gives its own default by setting
/// it on the configuration its sessions run under; the person's file
/// overrides it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DiagnosticsConfig {
    /// `off` (the default), `draft` or `automatic`.
    pub mode: DiagnosticsMode,
}
