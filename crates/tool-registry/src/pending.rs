// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for starting an agent session
// without waiting on the services it talks to for its clients. If your team
// needs expertise in agent session start-up then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Tools that are still on their way into a registry.
//!
//! A session can start before its tool servers answered. A call of a name
//! the registry does not hold yet may be a tool of such a server, so the
//! call waits for them ([`ToolRegistry::settle_for`]) before it is refused.
//!
//! [`ToolRegistry::settle_for`]: crate::ToolRegistry::settle_for

use async_trait::async_trait;

/// A source of tools that join the registry after the session started.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait PendingTools: Send + Sync {
    /// Returns when every tool that is going to join the registry within the
    /// source's bound has joined it.
    ///
    /// # Errors
    ///
    /// The reason the tools cannot be had (a required server did not start).
    async fn settle(&self) -> Result<(), String>;
}
