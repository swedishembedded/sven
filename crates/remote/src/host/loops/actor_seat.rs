// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in remotely driven agent sessions
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A connected host's session actor as the seat of its conversation's loop:
//! the loop's runs go through the server (its model, its artifacts, its
//! approvals and its upload of the journal).

use std::sync::Arc;

use async_trait::async_trait;
use sven_journal::Journal;
use sven_sdk::TokenPrices;
use sven_vocab::goal::Goal;
use sven_vocab::Notice;
use uuid::Uuid;

use super::package::Package;
use super::seat::LoopSeat;
use super::LoopHost;
use crate::host::commands::NoticeTurn;
use crate::host::loop_run::keep::Keeper;
use crate::host::loop_run::{Forward, RunContext};
use crate::host::SessionActor;
use crate::sessions::KeptLoop;

#[async_trait]
impl LoopSeat for SessionActor {
    fn id(&self) -> Uuid {
        self.id
    }

    fn loops(&self) -> &LoopHost {
        &self.loops
    }

    fn loops_mut(&mut self) -> &mut LoopHost {
        &mut self.loops
    }

    async fn journal(&mut self) -> Option<Journal> {
        SessionActor::journal(self).await
    }

    async fn journal_due(&mut self) {
        SessionActor::journal_due(self).await;
    }

    fn current_goal(&self) -> Option<Goal> {
        SessionActor::current_goal(self)
    }

    fn say(&self, line: &str) {
        crate::console::say!("{line}");
    }

    fn conversation_dir(&self) -> anyhow::Result<std::path::PathBuf> {
        SessionActor::conversation_dir(self)
    }

    /// The session's model through the server (none until one is chosen: a
    /// plan that takes no model turn needs none), the host's configuration
    /// with what its environment lends, the coding tools, rooted in the
    /// conversation's directory.
    fn engine(&self, package: Option<&Package>) -> anyhow::Result<sven_sdk::Engine> {
        let mut config = (*self.context.environment.merged(&self.context.config)).clone();
        // The package's scripts are found by the commands the run's tools
        // start; this process's `PATH` is not changed.
        config.tools.path_prefix = package.and_then(Package::bin).into_iter().collect();
        // The package's toolkits, confined, beside the environment's; the
        // run does not start without them.
        if let Some(package) = package {
            let mut servers = config.mcp_servers.clone();
            for (name, server) in package.servers()? {
                if servers.insert(name.clone(), server).is_some() {
                    anyhow::bail!("the package's MCP server `{name}` is named twice");
                }
            }
            config.use_package_servers(servers);
        }
        Ok(sven_sdk::Engine::builder()
            .config(Arc::new(config))
            .model_provider(self.run_model_provider()?)
            .toolset(sven_sdk::Toolset::coding())
            .project_root(self.conversation_dir()?)
            .build()?)
    }

    /// The price the host's configuration declares for the conversation's
    /// model; a call whose provider reports no cost is priced at it. None
    /// declared: such a call under a cost ceiling stops the run.
    fn token_prices(&self) -> Option<TokenPrices> {
        let model = self.model_config().ok()?;
        super::revise::declared_prices(&self.context.config, &model.provider, &model.name)
    }

    fn run_context(&self, journal: Journal, keeper: &Keeper) -> anyhow::Result<RunContext> {
        let workspace = self.conversation_dir()?;
        let versions = Arc::new(crate::host::versions::ServerVersions::new(
            self.context.client.clone(),
            self.id,
            workspace.clone(),
        ));
        Ok(RunContext {
            workspace,
            journal,
            forward: Forward {
                session_id: self.id,
                uploads: self.context.uploads.clone(),
                activity: Arc::clone(&self.activity),
                versions: Some(versions),
                superseded: self.loops.superseded.clone(),
                approvals: Some((self.approvals.clone(), self.context.asks.clone())),
                journals: Some(Arc::clone(&self.context.journals)),
                turns: self.loops.turn_source(),
            },
            keeper: keeper.clone(),
            token_prices: LoopSeat::token_prices(self),
        })
    }

    fn keeper_for(&self, kept: KeptLoop) -> Keeper {
        Keeper::new(
            self.context.sessions.clone(),
            self.id,
            kept,
            Arc::clone(&self.loops.kept_written),
        )
    }

    fn chosen_model_name(&self) -> Option<String> {
        self.model.clone()
    }

    async fn stop_running(&mut self) {
        SessionActor::stop_running(self).await;
    }

    async fn start_loop_turn(&mut self, notice: Notice) {
        self.notice(notice, NoticeTurn::Now { answer_id: None })
            .await;
    }
}
