// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent follow a
// plan inside the conversation a person works in, for its clients. If your
// team needs expertise in agent workflows that run on a person's own computer
// or on a connected host then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a conversation's loop host needs from the place it runs in
//! (SL-SPEC-014 PRO-6, TRM-8): the one writer of the loop's facts is a
//! session actor, on a connected host as in the terminal. The actor gives
//! its loop, its journal and what a run needs around it; everything a loop
//! does with them (commands, revisions, runs, the model's tool port) is the
//! same code for both and lives in the traits that extend this one.

use std::path::PathBuf;

use async_trait::async_trait;
use sven_journal::Journal;
use sven_sdk::TokenPrices;
use sven_vocab::goal::Goal;
use sven_vocab::Notice;
use uuid::Uuid;

use super::package::Package;
use super::LoopHost;
use crate::host::loop_run::keep::Keeper;
use crate::host::loop_run::RunContext;
use crate::sessions::KeptLoop;

/// The conversation a loop belongs to, as the loop host reaches it.
#[async_trait]
pub(in crate::host) trait LoopSeat: Send {
    /// The conversation's id: the loop's identity in the journal.
    fn id(&self) -> Uuid;

    fn loops(&self) -> &LoopHost;

    fn loops_mut(&mut self) -> &mut LoopHost;

    /// The conversation's journal; none when it cannot be opened, and then
    /// no command of the loop is taken.
    async fn journal(&mut self) -> Option<Journal>;

    /// Has what the journal holds that others read been sent on? A seat with
    /// no one to send it to does nothing.
    async fn journal_due(&mut self);

    /// The goal that drives the conversation, if any: a thread has one
    /// driver (DRV-2).
    fn current_goal(&self) -> Option<Goal>;

    /// A short name of the conversation, for the lines it says.
    fn short(&self) -> String {
        self.id().to_string()[..8].to_string()
    }

    /// A line for whoever watches the host, if anyone does.
    fn say(&self, line: &str);

    /// Where the conversation's tools and files live; a run works there.
    ///
    /// # Errors
    ///
    /// The directory cannot be used.
    fn conversation_dir(&self) -> anyhow::Result<PathBuf>;

    /// A harness engine for the conversation's runs: the model it talks to,
    /// the configuration with the package's scripts and toolkits, the coding
    /// tools, rooted in the conversation's directory.
    ///
    /// # Errors
    ///
    /// The engine cannot be built.
    fn engine(&self, package: Option<&Package>) -> anyhow::Result<sven_sdk::Engine>;

    /// What the conversation's model costs when its provider reports no
    /// cost, for `execution.limits.cost_usd`.
    fn token_prices(&self) -> Option<TokenPrices>;

    /// What a run of the conversation needs around it.
    ///
    /// # Errors
    ///
    /// The conversation's directory cannot be used.
    fn run_context(&self, journal: Journal, keeper: &Keeper) -> anyhow::Result<RunContext>;

    /// What the loop keeps of itself while a run has not ended, so that a
    /// restart can resume it: the keeper writes `kept` where the seat says.
    fn keeper_for(&self, kept: KeptLoop) -> Keeper;

    /// The model the conversation chose, for what the loop keeps.
    fn chosen_model_name(&self) -> Option<String>;

    /// Stops the turn that runs in the conversation, as the person's stop
    /// key does.
    async fn stop_running(&mut self);

    /// The loop's prompt goes to the conversation as the host's words and
    /// starts a turn; a prompt that arrives while a turn runs is held and
    /// told when it ends.
    async fn start_loop_turn(&mut self, notice: Notice);
}
