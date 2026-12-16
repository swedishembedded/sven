// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for servers that decide how much
// work each agent host takes on and hosts that keep to it, for its clients.
// If your team needs expertise in multi-agent capacity control then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The limits a server sets for a host, and the host keeps (SE-CAP-001 11.1:
//! the server decides, the host enforces locally).
//!
//! A host that keeps them says [`LIMITS_CAPABILITY`] among its capabilities;
//! the server then sends [`ControlCommand::SetLimits`](crate::ControlCommand::SetLimits)
//! on the host's command stream, after the host attaches and again whenever a
//! limit changes:
//!
//! ```json
//! {"seq": 12, "command": {"type": "set_limits", "subagents_max": 4,
//!                         "documents_max": 2, "document_memory_mb": 1024}}
//! ```
//!
//! The latest one the host takes applies to the whole host until another
//! comes or the host stops; a host starts with none. A field absent or `null`
//! lifts its limit; a field the host does not know is ignored, so a server
//! may add limits. A server sends it to no host that does not say the
//! capability, and an older host never says it: such a host keeps no limit,
//! as before.

use serde::{Deserialize, Serialize};

/// What a host that keeps the server's limits says among its capabilities.
pub const LIMITS_CAPABILITY: &str = "limits";

/// The limits a server sets for a host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostLimits {
    /// The most sub-agents (`task` delegations) that run at once on the
    /// host, all its sessions together. Past it a delegation waits in line,
    /// first come first served, and starts when one ends; none fails for
    /// waiting. `0` refuses every delegation with a reason the agent reads.
    /// Lowering it stops no running sub-agent. The host's status keeps
    /// reporting the sub-agents that run (`subagents_active`), never the
    /// ones waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents_max: Option<u32>,
    /// The most document conversions (`document_convert`) that run at once
    /// on the host, all its sessions together: the document processing
    /// budget. Past it a conversion is refused, saying so, and its activity
    /// fails with the reason `document_budget`; `0` refuses every one.
    /// Lowering it stops no running conversion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub documents_max: Option<u32>,
    /// The memory, in MiB, one document worker may use (the address space
    /// it limits itself to before it reads). Only ever lowers the host's own
    /// limit; a worker already running keeps the limit it started with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_memory_mb: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::CommandEnvelope;
    use crate::{ControlCommand, HOST_CAPABILITIES};

    fn limits_of(wire: &str) -> HostLimits {
        let envelope: CommandEnvelope = serde_json::from_str(wire).unwrap();
        match envelope.command {
            ControlCommand::SetLimits(limits) => limits,
            other => panic!("not set_limits: {other:?}"),
        }
    }

    #[test]
    fn the_server_sets_and_lifts_the_subagent_limit_on_the_command_stream() {
        assert_eq!(
            limits_of(r#"{"seq":1,"command":{"type":"set_limits","subagents_max":4}}"#),
            HostLimits {
                subagents_max: Some(4),
                ..HostLimits::default()
            }
        );
        let lifted = HostLimits::default();
        assert_eq!(
            limits_of(r#"{"seq":2,"command":{"type":"set_limits","subagents_max":null}}"#),
            lifted
        );
        assert_eq!(
            limits_of(r#"{"seq":3,"command":{"type":"set_limits"}}"#),
            lifted
        );
        // A limit a later server adds is ignored by this host.
        assert_eq!(
            limits_of(
                r#"{"seq":4,"command":{"type":"set_limits","subagents_max":2,"sessions_max":9}}"#
            ),
            HostLimits {
                subagents_max: Some(2),
                ..HostLimits::default()
            }
        );
        assert_eq!(
            serde_json::to_string(&ControlCommand::SetLimits(HostLimits {
                subagents_max: Some(4),
                ..HostLimits::default()
            }))
            .unwrap(),
            r#"{"type":"set_limits","subagents_max":4}"#
        );
    }

    #[test]
    fn the_server_sets_the_document_budget_and_an_older_server_sets_none() {
        let wire = r#"{"seq":5,"command":{"type":"set_limits","subagents_max":4,"documents_max":2,"document_memory_mb":512}}"#;
        assert_eq!(
            limits_of(wire),
            HostLimits {
                subagents_max: Some(4),
                documents_max: Some(2),
                document_memory_mb: Some(512),
            }
        );
        // A server before the budget (N-1) never sends it: no budget, as
        // before.
        let older = limits_of(r#"{"seq":6,"command":{"type":"set_limits","subagents_max":4}}"#);
        assert_eq!(
            (older.documents_max, older.document_memory_mb),
            (None, None)
        );
        let lifted = limits_of(
            r#"{"seq":7,"command":{"type":"set_limits","documents_max":null,"document_memory_mb":null}}"#,
        );
        assert_eq!(lifted, HostLimits::default());
    }

    #[test]
    fn every_host_says_it_keeps_the_limits() {
        assert!(HOST_CAPABILITIES.split(',').any(|c| c == LIMITS_CAPABILITY));
    }
}
