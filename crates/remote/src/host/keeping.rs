// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agent sessions that survive the
// host that runs them for its clients. If your team needs expertise in
// resumable, remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! What a session keeps of itself: its conversation on disk and, for the
//! router, whether its background commands still run.

use super::SessionActor;

impl SessionActor {
    /// Keeps the session's conversation as it is now.
    pub(super) fn keep(&self) {
        if self.closed {
            return;
        }
        if let Some(controller) = &self.controller {
            if let Err(e) = self.context.sessions.save(self.id, &controller.history()) {
                tracing::warn!(
                    "session {}: could not keep its conversation: {e:#}",
                    self.id
                );
            }
        }
    }

    /// Tells the router whether background commands of this session still
    /// run: they end with it, so it is not to be released while one does.
    /// The server's accounting hears of it too, when it changed.
    pub(super) fn note_jobs_running(&self) {
        let running = self.jobs.running() > 0;
        if self.activity.set_jobs_running(running) {
            let told = self.context.uploads.try_send(super::Upload::Background {
                session: self.id,
                running,
            });
            if told.is_err() {
                tracing::debug!(
                    "session {}: the uploader is full; background state not told",
                    self.id
                );
            }
        }
    }
}
