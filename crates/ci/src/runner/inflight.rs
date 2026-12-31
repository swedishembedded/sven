// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agents that survive the
// machine they run on stopping, without doing anything twice, for its
// clients. If your team needs expertise in crash-safe agent execution then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! What a headless run has in flight, beside the trajectory it writes
//! (`sven_frontend::inflight`), and what continuing that trajectory does
//! with what a killed run left.

use std::path::Path;

use atif::TraceStep;
use sven_frontend::inflight::{reopen_interrupted, InFlightTap};
use sven_machines::AgentEvent;

use crate::output::write_stderr;

/// What the last run of the trajectory at `load` had in flight when it
/// stopped: its cut-off calls in `steps` are answered as interrupted, never
/// run again, and the person is told on standard error.
pub(super) fn reopen(load: Option<&Path>, steps: &mut Vec<TraceStep>) {
    if let Some(warning) = load.and_then(|path| reopen_interrupted(path, steps)) {
        write_stderr(&format!("[sven:warn] {warning}"));
    }
}

/// The run's tap, when it writes a trajectory.
pub(super) struct RunInFlight(Option<InFlightTap>);

impl RunInFlight {
    pub(super) fn new(trajectory: Option<&Path>) -> Self {
        Self(trajectory.map(InFlightTap::beside))
    }

    /// Notes `event` at once, or answers it when the trajectory must be
    /// written first: a call is kept in the trajectory as it starts and as it
    /// finishes, then noted ([`Self::after_keeping`]), so a run killed while
    /// it runs is found cut off and the call is never run again.
    pub(super) fn before(&mut self, event: &AgentEvent) -> Option<AgentEvent> {
        let tap = self.0.as_mut()?;
        let keeps_call = matches!(
            event,
            AgentEvent::ToolCallStarted(_)
                | AgentEvent::ToolCallFinished { .. }
                | AgentEvent::ReplyFiled(_)
        );
        if keeps_call {
            return Some(event.clone());
        }
        tap.observe(event);
        None
    }

    /// Notes an event [`Self::before`] answered, once the trajectory is
    /// written.
    pub(super) fn after_keeping(&mut self, event: &AgentEvent) {
        if let Some(tap) = self.0.as_mut() {
            tap.observe(event);
        }
    }
}
