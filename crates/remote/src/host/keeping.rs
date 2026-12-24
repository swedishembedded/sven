// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agent sessions that survive the
// host that runs them for its clients. If your team needs expertise in
// resumable, remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! What a session keeps of itself: its conversation on disk, what it has
//! in flight (`sessions::inflight`) and, for the router, whether its
//! background commands still run.

use sven_control::activity::Operation;
use sven_machines::AgentEvent;

use super::{SessionActor, Upload};
use crate::sessions::InFlight;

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

    /// A background command ended: the server is told, and a server that
    /// can starts a turn on it (or holds it for the turn running), so the
    /// agent tells the person without anyone typing.
    pub(super) async fn job_ended(&self, ended: sven_tool_api::jobs::JobEnded) {
        self.note_jobs_running();
        crate::console::say!(
            "[{}]   background job {} ended: {}",
            self.short(),
            ended.id,
            ended.exit.described
        );
        self.send(sven_control::ControlEvent::JobEnded {
            session_id: self.id,
            text: ended.notice_text(),
        })
        .await;
    }

    /// Tells the router whether background commands of this session still
    /// run: they end with it, so it is not to be released while one does.
    /// The server's accounting hears of it too, when it changed.
    pub(super) fn note_jobs_running(&self) {
        let running = self.jobs.running() > 0;
        if self.activity.set_jobs_running(running) {
            let told = self.context.uploads.try_send(Upload::Background {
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

    /// Keeps what starts in flight: a call is kept in the conversation and
    /// noted before anything else of it happens here. Answers the call a
    /// finished event names, to be let go once its result is kept.
    pub(super) fn note_in_flight(&self, event: &AgentEvent) -> Option<String> {
        if self.closed {
            return None;
        }
        match event {
            AgentEvent::ToolCallStarted(call) => {
                self.keep();
                self.context
                    .sessions
                    .note_call_started(self.id, &call.id, &call.name);
                None
            }
            AgentEvent::ToolCallFinished { call_id, .. } => Some(call_id.clone()),
            _ => None,
        }
    }

    /// Reports what a restart cut off as the session opens again: an
    /// interrupted activity event for each operation, and a warning the
    /// person sees when a call may or may not have taken effect.
    pub(super) async fn report_interrupted(&self, interrupted: &InFlight) {
        let mut cut_off = Vec::new();
        if interrupted.turn {
            cut_off.push((Operation::ModelRequest, true));
        }
        cut_off.extend(
            interrupted
                .calls
                .iter()
                .map(|call| (Operation::Tool, call.retry_safe)),
        );
        for (operation, resumable) in cut_off {
            let _ = self
                .context
                .uploads
                .send(Upload::Interrupted {
                    session: self.id,
                    operation,
                    resumable,
                })
                .await;
        }
        let unsafe_calls = interrupted.calls.iter().filter(|c| !c.retry_safe).count();
        crate::console::say!(
            "[{}]   interrupted by a restart: {} call(s), {unsafe_calls} not safe to repeat",
            self.short(),
            interrupted.calls.len()
        );
        if unsafe_calls > 0 {
            self.upload(
                AgentEvent::Warning(format!(
                    "The agent's host restarted while this conversation was working: {unsafe_calls} \
                     tool call(s) may or may not have taken effect. They were not run again; the \
                     agent checks before repeating them."
                )),
                None,
            )
            .await;
        }
    }
}
