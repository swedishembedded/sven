// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A run whose loop changed, and a run that continues one (SL-SPEC-002
//! RUN-3, RUN-4).
//!
//! [`SUPERSEDE_SIGNAL`] tells a run that its loop has a new revision. The
//! task that runs is not changed or cut short: the run goes on until the walk
//! next stands between tasks (where a task outside any loop is entered, or at
//! a step of no task, such as the completion), records
//! [`TraceRecord::Superseded`] and rests in the terminal
//! [`HarnessState::Superseded`] with nothing in flight. A run that waits on
//! an uncertain task already stands between tasks and ends at once.
//!
//! A run started from a continuation skips each task the continuation
//! carried: the walk that reaches its entry records
//! [`TraceRecord::TaskCarried`] and goes on at the task's exit, with the
//! task's results already in the run state.
//!
//! Swedish Embedded AB implements solutions for continuing long agent work
//! after its definition changed for its clients. If your team needs expertise
//! in resumable, verifiable agent workflows then you can procure our services
//! by sending an email to info@swedishembedded.com.

use sven_hsm::{Context, Reaction};
#[cfg(doc)]
use sven_vocab::SUPERSEDE_SIGNAL;

use super::HarnessMachine;
use crate::run::{HarnessRunState, TraceRecord, Waiting};
use crate::state::HarnessState;

impl HarnessMachine {
    /// The loop changed: end at the next step between tasks.
    pub(super) fn on_supersede(
        &mut self,
        state: HarnessState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let mut run = self.run_state(ctx);
        run.superseding = true;
        // A loop at rest, Blocked or Paused, stands between tasks already
        // and nothing is in flight (SL-SPEC-014 RER-6).
        if matches!(state, HarnessState::Blocked | HarnessState::Paused) {
            return self.supersede_now(&mut run, ctx);
        }
        let waits_on_uncertain = run.awaiting == Some(Waiting::Person)
            && self.uncertain_task(&run, &run.current).is_some();
        if waits_on_uncertain {
            run.awaiting = None;
            run.inflight = None;
            return self.supersede_now(&mut run, ctx);
        }
        run.store(ctx);
        Reaction::handled()
    }

    /// Ends the run superseded where the walk stands.
    pub(super) fn supersede_now(
        &mut self,
        run: &mut HarnessRunState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        run.trace.push(TraceRecord::Superseded {
            step: run.current.clone(),
        });
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::Superseded,
            effects: Vec::new(),
            rationale: "the loop changed: the run is superseded".into(),
        }
    }

    /// Where the walk goes on when `step` enters a task the run carried
    /// over: the task's exit, with the skip recorded.
    pub(super) fn carried_exit(&self, run: &mut HarnessRunState, step: &str) -> Option<String> {
        let plan = self.run.plan();
        let task = plan.task_of(step)?;
        if !run.carried.contains_key(task) || plan.task_entry(task) != Some(step) {
            return None;
        }
        let exit = plan.task_exit(task)?.to_string();
        run.trace.push(TraceRecord::TaskCarried {
            step: step.to_string(),
            task: task.to_string(),
        });
        Some(exit)
    }

    /// A machine that starts its run from `continuation` instead of from
    /// nothing.
    ///
    /// # Errors
    ///
    /// Every problem [`crate::Continuation::check`] finds against the run's
    /// plan.
    pub fn with_continuation(
        mut self,
        continuation: crate::Continuation,
    ) -> Result<Self, Vec<String>> {
        continuation.check(self.run.plan())?;
        self.continuation = Some(Box::new(continuation));
        Ok(self)
    }
}
