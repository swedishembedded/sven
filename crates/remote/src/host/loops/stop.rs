// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for letting a person stop an agent
// at the step it is working on and decide what happens next, for its clients.
// If your team needs expertise in human oversight of long-running agent
// workflows then you can procure our services by sending an email to
// info@swedishembedded.com.

//! "Stop here" (SL-SPEC-014 UNB-3): a person blocks the step that runs.
//!
//! The turn of the conversation's agent that the step's prompt started ends,
//! and the step rests Blocked as "stopped by you" (the machine's half is the
//! `harness.loop.stop` signal). It is not a pause: the loop waits for the
//! person's decision as for any Blocked step.
//!
//! The command is refused unless a turn of this very step is in flight: a
//! step that runs a command, one that is not running, or one the person's
//! view had already left has nothing to stop, and a stale stop never lands
//! on the step that runs next.

use super::super::loop_run::Status;
use async_trait::async_trait;

use super::seat::LoopSeat;

/// A person's stop of the step that runs.
#[async_trait]
pub(in crate::host) trait Stopping: LoopSeat {
    /// Carries out a person's stop of `step`, which `active` says the run of
    /// this conversation's loop is (or is not) running.
    async fn stop_step(&mut self, step: &str, active: Option<Status>) -> Result<(), String> {
        let Some(run) = self
            .loops()
            .run
            .as_ref()
            .filter(|_| active == Some(Status::Running))
        else {
            return Err("no run of this loop is running".into());
        };
        if run.blocked() {
            return Err("the step rests Blocked already".into());
        }
        match self.loops().loop_turn_step() {
            Some(running) if running == step => {}
            Some(running) => {
                return Err(format!(
                    "step `{step}` is not the one that runs; `{running}` is"
                ));
            }
            None => {
                return Err(format!(
                    "step `{step}` is not taking a turn of the conversation now"
                ));
            }
        }
        // The run is told first: the turn's end is what it waits for.
        if !run.stop_step() {
            return Err("the run is not taking stops now".into());
        }
        // Marked first, so the turn's end that the abort causes is read as
        // the person's stop of the step; cleared when no turn was there to
        // abort, or the mark would block the step at the end of a later turn.
        self.loops_mut().stopping_step = true;
        if !self.stop_running().await {
            self.loops_mut().stopping_step = false;
        }
        Ok(())
    }
}

impl<T: LoopSeat> Stopping for T {}
