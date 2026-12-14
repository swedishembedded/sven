// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that work with every
// tool server they meet for its clients. If your team needs expertise in
// Model Context Protocol interoperability then you can procure our services
// by sending an email to info@swedishembedded.com.
//! How each configured server stands: connected, failed, disabled, still
//! starting, and how many tools and prompts it offers.

use super::McpManager;
use crate::health::{ServerStatus, ServerStatusSummary};

impl McpManager {
    /// Every configured server's status, by name.
    pub async fn server_statuses(&self) -> Vec<ServerStatusSummary> {
        let servers = self.servers.read().await;
        let config = self.config.read().await;
        let mut names: Vec<String> = config.keys().cloned().collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let (status, tool_count, prompt_count) = servers.get(&name).map_or_else(
                    || {
                        let status = match config.get(&name) {
                            Some(c) if !c.enabled => ServerStatus::Disabled,
                            _ => ServerStatus::Initializing,
                        };
                        (status, 0, 0)
                    },
                    |s| {
                        (
                            s.health.status.clone(),
                            s.health.tool_count,
                            s.health.prompt_count,
                        )
                    },
                );
                ServerStatusSummary {
                    name,
                    status,
                    tool_count,
                    prompt_count,
                }
            })
            .collect()
    }
}
