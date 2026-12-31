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

use std::future::Future;
use std::time::Duration;

use super::McpManager;

/// The longest a waiter goes without looking again, whether or not a change
/// was announced: a backstop for a state that moves without saying so, never
/// what a waiter normally wakes on.
const RECHECK: Duration = Duration::from_secs(1);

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

    /// Marks every server of `names` as connecting before its task runs, so
    /// a waiter that looks first never takes "no server yet" for "every
    /// server answered".
    pub(super) async fn mark_connecting(&self, names: &[String]) {
        let mut servers = self.servers.write().await;
        for name in names {
            let state = servers.entry(name.clone()).or_default();
            if matches!(state.health.status, crate::ServerStatus::Initializing) {
                state.health.status = crate::ServerStatus::Connecting;
            }
        }
    }

    /// Waits until [`Self::every_server_answered`], at most `timeout`; false
    /// when the time ran out first. It wakes when a server's state moves, so
    /// the last server answering releases it at that moment.
    pub async fn wait_until_answered(&self, timeout: Duration) -> bool {
        self.wait_until_answered_looking_every(timeout, RECHECK)
            .await
    }

    /// [`Self::wait_until_answered`] with another backstop than [`RECHECK`],
    /// for a test that shows the answer itself releases the wait.
    #[doc(hidden)]
    pub async fn wait_until_answered_looking_every(
        &self,
        timeout: Duration,
        recheck: Duration,
    ) -> bool {
        self.wait_until(timeout, recheck, || self.every_server_answered())
            .await
    }

    /// Waits until [`Self::every_server_answered`], within `bound` of the
    /// start of [`Self::connect_all`] (the whole bound when it has not begun):
    /// every server has its time from the same start, so the servers load in
    /// parallel and a session that asks late waits only for what is left of
    /// it. False when the bound passed first; the servers that did not answer
    /// are dropped from the start and their tools join when they load.
    pub async fn wait_until_settled(&self, bound: Duration) -> bool {
        let left = self.started.get().map_or(bound, |start| {
            bound.saturating_sub(tokio::time::Instant::now().saturating_duration_since(*start))
        });
        self.wait_until_answered(left).await
    }

    /// Waits until the connected server `server` lists at least one tool, at
    /// most `timeout`; false when the time ran out first.
    pub async fn wait_until_serving(&self, server: &str, timeout: Duration) -> bool {
        self.wait_until(timeout, RECHECK, || async {
            self.server_statuses().await.iter().any(|s| {
                s.name == server
                    && matches!(s.status, crate::ServerStatus::Connected)
                    && s.tool_count > 0
            })
        })
        .await
    }

    /// Looks at `ready` whenever a server's state moves, until it holds or
    /// `timeout` passes. The first look comes after the wait is subscribed,
    /// so a change in between is never missed.
    async fn wait_until<F, Fut>(&self, timeout: Duration, recheck: Duration, mut ready: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = bool>,
    {
        let mut changes = self.state_generation.subscribe();
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            changes.mark_unchanged();
            if ready().await {
                return true;
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return false;
            }
            let _ = tokio::time::timeout((deadline - now).min(recheck), changes.changed()).await;
        }
    }
}
