// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent session
// without waiting on the services it talks to for its clients. If your team
// needs expertise in agent session start-up then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The tool servers of a session that discloses its tools on request: the
//! session starts without them, and what needs them waits here.
//!
//! The servers connect in parallel from the start of the manager, each held
//! to the same bound. The discovery tool waits on [`ServersSettled::wait`]
//! before it answers, so its answer is made from the tools there are at that
//! time. A server that misses the bound is dropped from the wait; its tools
//! join when it answers.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use sven_mcp_client::{McpManager, McpServerConfig};
use sven_tool_api::Tool;
use sven_tool_registry::ToolRegistry;
use sven_turn::server_instructions::SharedServerInstructions;

use crate::registry::{guided_tools, Served};

/// The barrier "every tool server answered, or the bound passed".
pub struct ServersSettled {
    manager: Arc<McpManager>,
    servers: HashMap<String, McpServerConfig>,
    bound: Duration,
    /// The registry the servers' tools are put into when the wait ends, so
    /// whoever waited finds them there. Held weakly: the registry holds the
    /// discovery tool, which holds this.
    registry: OnceLock<Weak<ToolRegistry>>,
    /// The configured preload (`tools.preload`): names of tools that may be
    /// the servers', so they could not be preloaded at the start.
    preload: OnceLock<Vec<String>>,
    /// Every server answered: nothing is left to wait for.
    settled: AtomicBool,
}

impl ServersSettled {
    pub(crate) fn new(
        manager: Arc<McpManager>,
        servers: &HashMap<String, McpServerConfig>,
        bound_ms: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            manager,
            servers: servers.clone(),
            bound: Duration::from_millis(bound_ms),
            registry: OnceLock::new(),
            preload: OnceLock::new(),
            settled: AtomicBool::new(false),
        })
    }

    /// Names the registry that takes the tools of the servers when they
    /// have answered.
    /// `preload` names the tools to start with loaded, of which those of
    /// the servers are added then, and after them the tools that the
    /// servers' guidance names.
    pub(crate) fn bind(&self, registry: &Arc<ToolRegistry>, preload: &[String]) {
        let _ = self.registry.set(Arc::downgrade(registry));
        let _ = self.preload.set(preload.to_vec());
    }

    /// Waits until every enabled server answered or the bound passed, then
    /// has the registry take the tools there are.
    ///
    /// # Errors
    ///
    /// A server the configuration marks required did not start and offer a
    /// tool within its own timeout.
    pub async fn wait(&self) -> anyhow::Result<()> {
        if self.settled.load(Ordering::Acquire) {
            return Ok(());
        }
        let enabled = self.servers.values().any(|server| server.enabled);
        let answered = !enabled || self.manager.wait_until_settled(self.bound).await;
        if !answered {
            tracing::warn!("MCP tools not all available within the bound; they join later");
        }
        let required = crate::mcp_setup::require_servers(&self.manager, &self.servers).await;
        if let Some(registry) = self.registry.get().and_then(Weak::upgrade) {
            let tools = self.manager.tools().await;
            let told = SharedServerInstructions::default();
            told.set(crate::mcp_setup::instructions(&self.manager).await);
            let served: Vec<Served> = tools.iter().map(Served::from).collect();
            let guided = guided_tools(&told, &served);
            registry.replace_mcp_tools(
                tools
                    .into_iter()
                    .map(|tool| Arc::new(tool) as Arc<dyn Tool>)
                    .collect(),
            );
            if answered {
                registry.add_preload(self.preload.get().map_or(&[], Vec::as_slice));
                registry.add_preload(&guided);
            }
        }
        if answered && required.is_ok() {
            self.settled.store(true, Ordering::Release);
        }
        required
    }
}

#[async_trait::async_trait]
impl sven_tool_registry::PendingTools for ServersSettled {
    async fn settle(&self) -> Result<(), String> {
        self.wait().await.map_err(|error| format!("{error:#}"))
    }
}
