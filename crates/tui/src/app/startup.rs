// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that answer at once
// while the agent behind them starts, for its clients. If your team needs
// expertise in responsive agent terminals then you can procure our services
// by sending an email to info@swedishembedded.com.
//! What the terminal still waits for after its first frame (SL-SPEC-012
//! RSP-11): the session build runs on a worker, and the status line says so
//! until the session task hands over its tool servers.

/// What the session build still holds back.
#[derive(Debug, Default)]
pub(crate) struct Startup {
    /// The session task has not yet built its session: the model, the tool
    /// servers and the project's context are loading.
    pub(crate) session_pending: bool,
}

impl Startup {
    /// What the status line says, or nothing once the session is ready. A
    /// message sent meanwhile waits in the agent's channel; the line says so
    /// (RSP-12).
    pub(crate) fn status(&self, message_waits: bool) -> Option<String> {
        self.session_pending.then(|| {
            if message_waits {
                "Starting: your message waits for the model and tool servers"
            } else {
                "Starting: model and tool servers"
            }
            .to_string()
        })
    }
}
