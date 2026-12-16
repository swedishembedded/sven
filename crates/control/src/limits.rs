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
//! {"seq": 12, "command": {"type": "set_limits", "subagents_max": 4}}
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
                subagents_max: Some(4)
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
                subagents_max: Some(2)
            }
        );
        assert_eq!(
            serde_json::to_string(&ControlCommand::SetLimits(HostLimits {
                subagents_max: Some(4)
            }))
            .unwrap(),
            r#"{"type":"set_limits","subagents_max":4}"#
        );
    }

    #[test]
    fn every_host_says_it_keeps_the_limits() {
        assert!(HOST_CAPABILITIES.split(',').any(|c| c == LIMITS_CAPABILITY));
    }
}
