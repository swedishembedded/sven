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
