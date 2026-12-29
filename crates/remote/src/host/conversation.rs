// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The conversation a session holds: a message submitted to it, the turns
//! the server took back, and clearing it.

use sven_control::SessionState;
use sven_machines::AgentEvent;
use sven_model::Message;
use sven_vocab::AgentMode;
use tokio::sync::mpsc;

use super::{attachments, SessionActor};

impl SessionActor {
    /// Takes turns back: the conversation becomes exactly `history`, the
    /// server's flat text (tool calls of the turns kept are lost, as for a
    /// session the host never ran). A turn still running is cancelled and the
    /// live session let go; the next input opens a new one on `history`. The
    /// kept copy is replaced too, so a restart does not bring the old turns
    /// back, and so is its goal. Events the cancelled turn had not delivered yet are dropped: they
    /// would otherwise end the answer started next.
    pub(super) async fn replace_conversation(&mut self, history: Vec<Message>) {
        // An opening made on the old conversation is of no use.
        self.drop_opening();
        if let Some(controller) = self.controller.take() {
            controller.cancel().await;
        }
        let (events_tx, events_rx) = mpsc::channel(1024);
        self.events_tx = events_tx;
        self.events_rx = events_rx;
        self.answers.forget();
        self.held_notices.clear();
        // The turns they waited behind are taken back with the conversation:
        // their answers end, empty.
        for queued in std::mem::take(&mut self.queued) {
            self.upload(AgentEvent::TurnComplete, queued.answer_id)
                .await;
        }
        if self.working {
            self.state(SessionState::Idle).await;
        }
        self.unfinished = None;
        self.history = history;
        // The goal belongs to the place that heard it: a conversation that
        // arrives here with a new history does not bring its goal along, and
        // one kept from an earlier visit must not come back with it.
        self.keep_goal(None);
        if self.closed {
            return;
        }
        if let Err(e) = self.context.sessions.save(self.id, &self.history) {
            tracing::warn!(
                "session {}: could not keep its replaced conversation: {e:#}",
                self.id
            );
        }
    }
    /// Posts the person's input: its text, and with it the images the model
    /// takes, as one message.
    pub(super) async fn submit(&mut self, input: attachments::Attached) -> anyhow::Result<()> {
        let model = self.model_config()?;
        self.state(SessionState::Running).await;
        self.expect_ending();
        let mut input = input;
        let opened = self.controller.is_none();
        if opened {
            // Waits for the opening the host began when it learned of the
            // conversation, or begins one.
            self.ensure_controller().await?;
            // The session's skills are known from here: the first message is
            // told of the apps it names, as every later one is when taken.
            self.note_mentions(&mut input.text);
        }
        let Some(controller) = &mut self.controller else {
            anyhow::bail!("the session has no controller");
        };
        if !input.images.is_empty() {
            let mut parts = vec![sven_model::ContentPart::text(input.text)];
            parts.extend(input.images);
            controller
                .submit_parts(parts, Some(AgentMode::Agent), Some(model))
                .await?;
        } else {
            // A model chosen since the opening began takes the session over.
            controller
                .submit(input.text, Some(AgentMode::Agent), Some(model))
                .await?;
        }
        Ok(())
    }
    /// Starts the session over with no conversation: the live one is let go
    /// and its kept copy emptied, so a restart does not bring it back. Its
    /// goal goes with it.
    pub(super) fn clear(&mut self) {
        self.controller = None;
        self.drop_opening();
        self.held_notices.clear();
        self.history.clear();
        self.unfinished = None;
        self.keep_goal(None);
        if let Err(e) = self.context.sessions.save(self.id, &[]) {
            tracing::warn!(
                "session {}: could not clear its kept conversation: {e:#}",
                self.id
            );
        }
    }
}
