// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Steering a harness run while it executes.
//!
//! [`HarnessRun::steering`](super::HarnessRun::steering) hands the host a
//! [`HarnessSteering`] before [`execute`](super::HarnessRun::execute) takes
//! the run; the handle reaches the run only while it executes. A steer is an
//! input event of the run's machine, so a recording holds it and a replay
//! re-dispatches it: the next model turn of an agent step reads it as the
//! person's message (`docs/reference/harnesses.md`, Steering).
//!
//! Swedish Embedded AB implements solutions for correcting an autonomous
//! agent run without stopping it for its clients. If your team needs
//! expertise in supervised agent workflows then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::sync::{Arc, Mutex};

use sven_bootstrap::RuntimeHandle;

/// Hands a person's message to a harness run while it executes. Clones
/// steer the same run.
#[derive(Clone, Default)]
pub struct HarnessSteering {
    session: Arc<Mutex<Option<RuntimeHandle>>>,
}

impl HarnessSteering {
    /// Hands `text` to the run, for the next model turn of an agent step:
    /// the one running, or the next to start. `false`, and nothing was
    /// handed over, when the run is not executing or its event queue is
    /// full; never waits.
    #[must_use]
    pub fn steer(&self, text: &str) -> bool {
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|session| session.try_steer(text.to_string()))
    }

    /// Hands a person's answer at the person gate `gate` to the run. It
    /// settles the gate when the run waits there; an answer for a gate the
    /// run does not wait at changes nothing. `false`, and nothing was handed
    /// over, when the run is not executing or its event queue is full.
    #[must_use]
    pub fn answer(&self, gate: &str, answer: &sven_vocab::PersonAnswer) -> bool {
        self.signal(
            sven_vocab::PERSON_ANSWER_SIGNAL,
            serde_json::json!({ "gate": gate, "answer": answer }),
        )
    }

    /// A person's control of the goal of task `task`'s agent while its step
    /// runs: change the objective, clear the goal, or mark it met so the run
    /// goes on to the next step. Recorded as the decision of `by`. A control
    /// for a task whose agent is not working toward a goal changes nothing.
    /// `false`, and nothing was handed over, when the run is not executing or
    /// its event queue is full.
    #[must_use]
    pub fn goal(&self, task: &str, control: &sven_vocab::GoalControl, by: Option<&str>) -> bool {
        self.signal(
            sven_vocab::GOAL_CONTROL_SIGNAL,
            sven_harness_runtime::goal_control_payload(task, control, by),
        )
    }

    /// A person's decision on the uncertain task `task` the run waits at: an
    /// interrupted task with an effect outside the machine (`effect:
    /// external`). `Done` and `Skip` go on after it, `Redo` runs it again as
    /// a new attempt. Recorded as the decision of `by`. A decision for a task
    /// the run does not wait on changes nothing. `false`, and nothing was
    /// handed over, when the run is not executing or its queue is full.
    #[must_use]
    pub fn resolve(&self, task: &str, decision: sven_vocab::Resolution, by: Option<&str>) -> bool {
        self.signal(
            sven_vocab::RESOLVE_SIGNAL,
            sven_harness_runtime::resolve_payload(task, decision, by),
        )
    }

    /// Asks the run to rest at its next boundary, after the turn it waits
    /// for has ended (SL-SPEC-014 PLY-6). `false`, and nothing was handed
    /// over, when the run is not executing or its queue is full.
    #[must_use]
    pub fn pause(&self) -> bool {
        self.signal(
            sven_vocab::loop_calls::LOOP_PAUSE_SIGNAL,
            serde_json::json!({}),
        )
    }

    /// A person's "Stop here" (SL-SPEC-014 UNB-3): the step whose conversation
    /// turn is in flight rests Blocked as "stopped by you" when that turn
    /// ends. The caller ends the turn itself; this is the run's half. A stop
    /// that finds no such turn changes nothing. `false`, and nothing was
    /// handed over, when the run is not executing or its queue is full.
    #[must_use]
    pub fn stop_step(&self) -> bool {
        self.signal(
            sven_vocab::loop_calls::LOOP_STOP_SIGNAL,
            serde_json::json!({}),
        )
    }

    /// Tells the run that its loop has a new revision (SL-SPEC-002 RUN-3):
    /// the task that runs is not cut short, and the run ends superseded at
    /// the next step between tasks, leaving its state
    /// ([`super::HarnessRun::checkpoint`]) for the run that continues it
    /// ([`super::Harness::continuation`]). `false`, and nothing was handed
    /// over, when the run is not executing or its queue is full.
    #[must_use]
    pub fn supersede(&self) -> bool {
        self.signal(sven_vocab::SUPERSEDE_SIGNAL, serde_json::json!({}))
    }

    /// Sends the run's machine the input event `name` with `payload`, as the
    /// steering channel does: a recording holds it and a replay re-dispatches
    /// it.
    fn signal(&self, name: &str, payload: serde_json::Value) -> bool {
        let event = sven_hsm::Event::Internal(sven_hsm::InternalEvent::Custom {
            name: name.to_string(),
            payload,
        });
        self.session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|session| session.sink().try_emit(event))
    }

    /// The run's session started (`Some`) or ended (`None`).
    pub(super) fn attach(&self, session: Option<RuntimeHandle>) {
        *self
            .session
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = session;
    }
}

impl super::HarnessRun {
    /// The handle that steers this run while it executes; take it before
    /// [`execute`](Self::execute).
    #[must_use]
    pub fn steering(&self) -> HarnessSteering {
        self.steering.clone()
    }
}
