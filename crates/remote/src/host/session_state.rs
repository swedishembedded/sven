// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! A session's working/idle state: what the host keeps and tells the server
//! when it changes.

use sven_control::{ControlEvent, SessionState};

use super::SessionActor;

impl SessionActor {
    pub(super) async fn state(&mut self, state: SessionState) {
        if state != SessionState::Running {
            self.journal_due().await;
        }
        self.working = state == SessionState::Running;
        // What is in flight is kept from a turn's start to its end.
        if !self.closed {
            if self.working {
                self.context.sessions.note_turn(self.id);
            } else {
                self.context.sessions.note_settled(self.id);
            }
        }
        self.activity.set_working(self.working);
        self.note_jobs_running();
        self.send(ControlEvent::SessionState {
            session_id: self.id,
            state,
        })
        .await;
    }
}
