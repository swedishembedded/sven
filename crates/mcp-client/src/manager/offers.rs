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

    /// Whether any connected server has listed at least one tool, counting
    /// the ones the model is not shown: a session waiting for its servers
    /// stops waiting once one has answered with its tools, even when every
    /// one of them is sven's own (an account whose person connected nothing).
    pub async fn listed_tools(&self) -> bool {
        self.servers
            .read()
            .await
            .values()
            .any(|state| state.health.status.is_connected() && !state.tools.is_empty())
    }
}
