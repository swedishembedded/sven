// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent session
// without waiting on the services it talks to for its clients. If your team
// needs expertise in agent session start-up then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The first phase of building a session: the model it talks to and the
//! servers it is served by (their tools and the skills they offer), each a
//! stage of the turn that opens the session.

use std::sync::Arc;

use sven_mcp_client::{McpEvent, McpManager};
use sven_model_drivers::ModelConfig;
use sven_turn::trace::{Outcome, Stage};
use tokio::sync::mpsc;

use super::RuntimeBuilder;
use crate::context::BuiltinTools;
use crate::mcp_settle::ServersSettled;

impl RuntimeBuilder {
    /// The provider `config` describes: an injected one (see
    /// `with_model_provider`) wins over the config-constructed one, which is
    /// how metering and gateway wrappers get between the kernel and the model.
    /// Owns what it needs, so it runs beside [`Self::connect_servers`].
    pub(super) async fn resolve_model(
        injected: Option<Arc<dyn sven_model::ModelProvider>>,
        trace: sven_turn::trace::TurnTrace,
        config: ModelConfig,
    ) -> anyhow::Result<Arc<dyn sven_model::ModelProvider>> {
        if let Some(provider) = injected {
            return Ok(provider);
        }
        let span = trace.open(Stage::ModelProbe);
        let probed = crate::model_provider::probed(&config).await;
        span.finish(Outcome::of(&probed));
        probed
    }

    /// Connects the configured MCP servers, then adds the skills the signed-in
    /// server offers (once per session) and binds the configured origins to
    /// every skill the session holds.
    ///
    /// A session that discloses its tools on request does not wait for the
    /// servers: it gets the barrier its discovery tool waits on instead
    /// ([`ServersSettled`]), so its first turn starts at once. A session
    /// that lists its tools in full waits here, within the bound.
    pub(super) async fn connect_servers(
        &mut self,
    ) -> anyhow::Result<(
        Arc<McpManager>,
        mpsc::Receiver<McpEvent>,
        Option<Arc<ServersSettled>>,
    )> {
        let reused_mcp = self.shared_mcp_manager.is_some();
        let deferred = self.config.tools.disclosure.mode
            == sven_tool_registry::Disclosure::Deferred
            && !self.runtime_ctx.no_tools
            && self.wait_for_mcp_tools_ms.is_some();
        let (manager, events) = crate::mcp_setup::connect(crate::mcp_setup::McpSetup {
            shared: self.shared_mcp_manager.take(),
            no_builtin_tools: self.builtin_tools == BuiltinTools::None
                || self.config.agent.profile == crate::RunProfile::Compact,
            servers: &self.config.mcp_servers,
            allow_interactive_oauth: self.allow_interactive_oauth,
            wait_for_tools_ms: self.wait_for_mcp_tools_ms,
            defer_wait: deferred,
            trace: &self.runtime_ctx.trace,
        })
        .await?;
        let span = self.runtime_ctx.trace.open(Stage::SkillsLoad);
        // A rebuilt session keeps the skills it already has.
        let served = (!reused_mcp)
            .then(|| {
                self.runtime_ctx
                    .served_skills
                    .clone()
                    .or_else(|| crate::connectors::served_skills(std::time::Duration::ZERO))
            })
            .flatten();
        let skills = (&self.runtime_ctx.skills, &self.config.skills);
        let settled = self
            .wait_for_mcp_tools_ms
            .filter(|_| deferred)
            .map(|bound| {
                ServersSettled::new(
                    Arc::clone(&manager),
                    &self.config.mcp_servers,
                    bound,
                    self.runtime_ctx.servers_settled.clone().unwrap_or_default(),
                )
            });
        match (&settled, served) {
            // The server that serves the skills may not have answered yet:
            // they join when the servers settled; the skill tool reads the
            // list as it is when it is asked.
            (Some(settled), Some(served)) => {
                crate::connectors::settle_skills(&manager, skills, None).await;
                let (manager, skills, config) = (
                    Arc::clone(&manager),
                    skills.0.clone(),
                    self.config.skills.clone(),
                );
                // The servers settle in the background in any case (once the
                // session's registry is bound), so the tools their guidance
                // names join the session when they answer; the skills follow.
                settled.then(async move {
                    crate::connectors::settle_skills(&manager, (&skills, &config), Some(&served))
                        .await;
                });
            }
            (_, served) => {
                crate::connectors::settle_skills(&manager, skills, served.as_ref()).await;
            }
        }
        crate::connectors::settle_agents(&self.runtime_ctx.agents, &self.config.skills);
        span.finish(Outcome::Ok);
        Ok((manager, events, settled))
    }
}
