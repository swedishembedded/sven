// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for agents a person can redirect
// while they work for its clients. If your team needs expertise in
// interruptible, remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! What happens to messages a person sends while a turn runs: handed to the
//! turn as steering, answered together when the turn takes them, sent as
//! the next message when it ends without them, or queued for after it.

use sven_machines::AgentEvent;

use super::{attachments, SessionActor};

/// A message sent to steer the running turn, and the answer it is shown as.
#[derive(Debug)]
pub(super) struct Steer {
    pub(super) answer_id: Option<String>,
    /// Its turn asks about every call ([`Turn::ask_every_tool`](crate::approvals::Turn::ask_every_tool)).
    pub(super) ask_every_tool: bool,
    pub(super) input: attachments::Attached,
}

impl SessionActor {
    /// A message that arrived while a turn runs steers that turn only when
    /// it carries the same authority: one someone else sent never rides on
    /// the owner's turn, nor the owner's on theirs. Otherwise it waits and
    /// is answered as soon as the turn ends (one being stopped may still be
    /// winding a long tool down), never refused.
    pub(super) async fn hold_for_running_turn(&mut self, input: attachments::Attached) {
        let same_authority = self.turn.get().ask_every_tool == self.asking_every_tool;
        let may_steer = self.steering_input && same_authority;
        // Its journal entries name its answer from where the turn takes it.
        if let (true, Some(journal)) = (may_steer, &self.journal) {
            journal.steering(self.asking.clone());
        }
        let steers = may_steer && self.steer(&input).await;
        let held = Steer {
            answer_id: self.asking.clone(),
            ask_every_tool: self.asking_every_tool,
            input,
        };
        if steers {
            crate::console::say!("[{}]   steering the running turn", self.short());
            self.steering.push_back(held);
        } else {
            let running = self.work_log.running(std::time::Instant::now());
            crate::console::say!(
                "[{}]   queued behind the running turn ({running})",
                self.short()
            );
            self.queued.push_back(held);
        }
    }

    /// Hands `input` to the running turn, to take at its next safe point.
    /// False when there is no live session to take it.
    pub(super) async fn steer(&self, input: &attachments::Attached) -> bool {
        let Some(controller) = &self.controller else {
            return false;
        };
        let paths = input
            .image_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        controller.steer(input.text.clone(), paths).await
    }

    /// The turn took every steering message sent so far: the answer it was
    /// writing ends here, and from now on it writes the last steering
    /// message's answer. Ones sent before that are answered together with
    /// it, so theirs end empty.
    pub(super) async fn steered(&mut self) {
        let Some(last) = self.steering.pop_back() else {
            return;
        };
        let ended = self.answers.current();
        self.upload(AgentEvent::TurnComplete, ended).await;
        self.answers.ended();
        for earlier in std::mem::take(&mut self.steering) {
            self.upload(AgentEvent::TurnComplete, earlier.answer_id)
                .await;
        }
        // The turn goes on as the last steering message's answer, of the
        // same authority (only such a message steers it).
        self.start_turn(last.answer_id.clone(), last.ask_every_tool)
            .await;
        self.answers.expect(last.answer_id);
    }

    /// The turn ended without taking the steering messages sent to it: they
    /// are the next message, as one, answered as the last one's answer.
    /// After a stop they are first in line, each its own: the person stopped
    /// the turn, not the messages, which the agent never saw (a turn's
    /// steering is dropped when the next starts), so each is still answered
    /// (`HostStops.lean`, `a_stopped_turn_puts_its_steering_first`). One the
    /// person stops too is dropped there ([`Self::stop`]).
    pub(super) async fn steer_left_over(&mut self, stopped: bool) {
        if stopped {
            for steer in std::mem::take(&mut self.steering).into_iter().rev() {
                self.queued.push_front(steer);
            }
            return;
        }
        let Some(last) = self.steering.pop_back() else {
            return;
        };
        let earlier = std::mem::take(&mut self.steering);
        let mut input = attachments::Attached::default();
        for steer in earlier {
            self.upload(AgentEvent::TurnComplete, steer.answer_id).await;
            input.join(steer.input);
        }
        input.join(last.input);
        self.asking = last.answer_id;
        self.expecting = false;
        // Only messages of one authority steer one turn, so the joined ones
        // are of `last`'s.
        self.start_turn(self.asking.clone(), last.ask_every_tool)
            .await;
        if let Err(e) = self.submit(input).await {
            self.fail(&format!("{e:#}")).await;
        }
        self.asking = None;
    }

    /// The next message sent while a turn ran, now that it ended: answered
    /// as its own answer. The rest wait for the turn this one starts.
    pub(super) async fn answer_queued(&mut self) {
        if self.working {
            return;
        }
        let Some(next) = self.queued.pop_front() else {
            return;
        };
        self.asking = next.answer_id;
        self.expecting = false;
        self.start_turn(self.asking.clone(), next.ask_every_tool)
            .await;
        if let Err(e) = self.submit(next.input).await {
            self.fail(&format!("{e:#}")).await;
        }
        self.asking = None;
    }

    /// The inputs held behind a stopped answer, once it ended.
    pub(super) async fn release_held(&mut self) {
        while let Some(input) = self.answers.release() {
            self.take(input).await;
        }
    }
}
