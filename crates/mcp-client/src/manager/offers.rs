// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent use the
// accounts its person connected without the agent holding any sign-in, for
// its clients. If your team needs expertise in MCP and OAuth integration then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a server offers sven itself, beyond what the model is shown: the
//! account's connect tools, which sven calls on the model's behalf after the
//! person said yes.

use super::McpManager;

impl McpManager {
    /// Whether the connected server `server` offers `tool`, under the name
    /// the server gives it, whether or not the model is shown it
    /// ([`crate::McpServerConfig::hidden_tools`]).
    pub async fn server_offers(&self, server: &str, tool: &str) -> bool {
        self.servers.read().await.get(server).is_some_and(|state| {
            state.health.status.is_connected() && state.tools.iter().any(|t| t.name == tool)
        })
    }

    /// Whether every enabled server has answered once: connected (its tools
    /// listed, whether or not the model is shown them), failed, waiting for
    /// a sign-in, or retrying after a failure. A session waits for this, so
    /// it starts with the tools of every server that connects at all, and
    /// one whose every tool is sven's own (an account with nothing
    /// connected) does not hold it up.
    pub async fn every_server_answered(&self) -> bool {
        self.server_statuses().await.iter().all(|server| {
            !matches!(
                server.status,
                crate::ServerStatus::Initializing | crate::ServerStatus::Connecting
            )
        })
    }
}
