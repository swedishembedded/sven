// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What lets a loop drive an agent: the runner its `loop` tool is built with.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, for its clients. If your
//! team needs expertise in embeddable agent sessions then you can procure our
//! services by sending an email to info@swedishembedded.com.

use async_trait::async_trait;
use sven_bootstrap::loop_tool::{LoopRun, LoopRunReport, LoopRunner};

/// The runner of an agent that a loop drives: it starts no loop of its own
/// (the loop is the conversation's), and answers the calls of the one that
/// drives it at its desk.
#[derive(Debug)]
pub(super) struct DeskRunner(pub(super) std::sync::Arc<sven_harness_runtime::LoopDesk>);

#[async_trait]
impl LoopRunner for DeskRunner {
    async fn run(&self, _request: LoopRun) -> anyhow::Result<LoopRunReport> {
        anyhow::bail!("this conversation is driven by a loop; it starts no other")
    }

    fn desk(&self) -> Option<std::sync::Arc<sven_harness_runtime::LoopDesk>> {
        Some(std::sync::Arc::clone(&self.0))
    }
}
