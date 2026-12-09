// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The calls a run holds for a person's approval, as its state records them.
//!
//! The machine's approval flow reads and writes these; they live in the run
//! state so a checkpoint carries every held call and a resumed run asks about
//! them again in order.
//!
//! Swedish Embedded AB implements programmable, data-defined agent harnesses
//! for its clients. If your team needs expertise in human approval of
//! unattended agent work then you can procure our services by sending an
//! email to info@swedishembedded.com.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_hsm::ids::ToolCallId;
use sven_hsm::ToolCapability;

/// A tool call as it was issued: what a held call is run as once approved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldCall {
    /// The tool's name.
    pub name: String,
    /// The capability the call was authorized as.
    pub capability: ToolCapability,
    /// The call's arguments.
    pub args: Value,
}

/// A call the permission gate held for a person, as the gate reported it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeldGate {
    /// The held call.
    pub call_id: ToolCallId,
    /// The capability bucket that needs approval.
    pub capability: ToolCapability,
    /// What the person is asked to approve.
    pub description: String,
}
