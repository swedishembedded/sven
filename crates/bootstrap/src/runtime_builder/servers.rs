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

impl RuntimeBuilder {
    /// The provider `config` describes: an injected one (see
    /// `with_model_provider`) wins over the config-constructed one, which is
    /// how metering and gateway wrappers get between the kernel and the model.
    pub(super) async fn model_provider(
        &mut self,
        config: &ModelConfig,
    ) -> anyhow::Result<Arc<dyn sven_model::ModelProvider>> {
        if let Some(provider) = self.model_provider_override.take() {
            return Ok(provider);
        }
        let span = self.runtime_ctx.trace.open(Stage::ModelProbe);
        let probed = crate::model_provider::probed(config).await;
        span.finish(Outcome::of(&probed));
        probed
    }

    /// Connects the configured MCP servers, then adds the skills the signed-in
    /// server offers (once per session) and binds the configured origins to
    /// every skill the session holds.
    pub(super) async fn connect_servers(
        &mut self,
    ) -> anyhow::Result<(Arc<McpManager>, mpsc::Receiver<McpEvent>)> {
        let reused_mcp = self.shared_mcp_manager.is_some();
        let (manager, events) = crate::mcp_setup::connect(crate::mcp_setup::McpSetup {
            shared: self.shared_mcp_manager.take(),
            no_builtin_tools: self.builtin_tools == BuiltinTools::None
                || self.config.agent.profile == crate::RunProfile::Compact,
            servers: &self.config.mcp_servers,
            allow_interactive_oauth: self.allow_interactive_oauth,
            wait_for_tools_ms: self.wait_for_mcp_tools_ms,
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
        crate::connectors::settle_skills(&manager, skills, served.as_ref()).await;
        crate::connectors::settle_agents(&self.runtime_ctx.agents, &self.config.skills);
        span.finish(Outcome::Ok);
        Ok((manager, events))
    }
}
