// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! The requests a session's host carries out on the session itself rather
//! than sending them as a message: `/compact`, `/goal` and the server's
//! notices.

use sven_control::SessionState;
use sven_model::Message;
use sven_vocab::goal::{Goal, GoalCommand};
use sven_vocab::Notice;

use super::SessionActor;
use crate::printable::printable;

/// The most notices held for a session while its turn runs.
const MAX_HELD_NOTICES: usize = 16;

/// What a server's `notify` asks of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NoticeTurn {
    /// Nothing now: the agent reads the notice with its next turn.
    Later,
    /// Answer it now, as the answer the server began for it (an older server
    /// names none).
    Now { answer_id: Option<String> },
}

impl SessionActor {
    /// A log line that says what happened and how many bytes of text it
    /// concerned, never the text: a host's lines are relayed into its
    /// operator's log.
    pub(super) fn say_sized(&self, what: &str, bytes: usize) {
        crate::console::say!("[{}]   {what}, {bytes} bytes", self.short());
    }

    /// `/compact`: the session summarises its conversation now. The answer
    /// is the kernel's own: `ContextCompacted` with the summary, or a warning
    /// when there is nothing to summarise, then `TurnComplete`. What the
    /// kernel cannot answer is answered here, so the server never waits for
    /// an ending that will not come: a turn still running (the request is
    /// refused, never queued) and a mode that cannot compact.
    pub(super) async fn compact(&mut self) {
        if self.working {
            self.journal_command("compact", Some("a turn is running"))
                .await;
            self.reply("Cannot compact now: a turn is running. Stop it or wait for it to finish.")
                .await;
            return;
        }
        self.journal_command("compact", None).await;
        if let Err(e) = self.start_compaction().await {
            self.fail(&format!("{e:#}")).await;
        }
    }

    async fn start_compaction(&mut self) -> anyhow::Result<()> {
        self.ensure_controller().await?;
        self.state(SessionState::Running).await;
        self.expect_ending();
        let Some(controller) = &self.controller else {
            return Ok(());
        };
        match controller.compact().await {
            Ok(()) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// `notify`: the server tells the conversation something. It joins the
    /// conversation as the host's, never as the person's, and the session
    /// answers it only when the server asked for a turn. While a turn runs it
    /// is held (a message cannot be slipped between a tool call and its
    /// result) and told when the turn ends.
    pub(super) async fn notice(&mut self, notice: Notice, turn: NoticeTurn) {
        if self.working {
            if self.held_notices.len() >= MAX_HELD_NOTICES {
                tracing::warn!("session {}: too many notices held; dropped one", self.id);
                return;
            }
            self.held_notices.push_back((notice, turn));
            return;
        }
        crate::console::say!(
            "[{}]   notice {}, {} bytes",
            self.short(),
            printable(&notice.kind),
            notice.text.len()
        );
        let starts = matches!(turn, NoticeTurn::Now { .. });
        let from_loop = notice.from == sven_vocab::NoticeFrom::Loop;
        if let Err(e) = self.deliver_notice(notice, turn).await {
            tracing::warn!("session {}: a notice was not delivered: {e:#}", self.id);
            if starts {
                if from_loop {
                    self.loops
                        .abandon_turn(&format!("the loop's turn did not start: {e:#}"));
                }
                self.fail(&format!("{e:#}")).await;
            }
        }
        self.asking = None;
    }

    /// Tells the notices held during a turn, oldest first, until one starts
    /// a turn of its own.
    pub(super) async fn tell_held_notices(&mut self) {
        while !self.working {
            let Some((notice, turn)) = self.held_notices.pop_front() else {
                return;
            };
            self.notice(notice, turn).await;
        }
    }

    async fn deliver_notice(&mut self, notice: Notice, turn: NoticeTurn) -> anyhow::Result<()> {
        let start_turn = matches!(turn, NoticeTurn::Now { .. });
        // The loop's turn begins here, not when the prompt was asked for: a
        // prompt held behind a person's turn is not yet the loop's turn.
        if start_turn && notice.from == sven_vocab::NoticeFrom::Loop {
            self.loops.turn = self.loops.turn_next.take();
            self.loops.desk.begin_turn();
        }
        // No live session and no turn wanted: the conversation kept gains it,
        // and the session that opens on it next finds it there.
        if self.controller.is_none() && !start_turn {
            self.history.push(Message::user(notice.frame()));
            self.context.sessions.save(self.id, &self.history)?;
            return Ok(());
        }
        self.ensure_controller().await?;
        if let NoticeTurn::Now { answer_id } = turn {
            self.state(SessionState::Running).await;
            // The site's own turn (a wake, another of the person's sessions):
            // the owner's, as the answer the site began for it, so its tool
            // requests are judged as that answer's.
            self.asking = answer_id;
            self.start_turn(self.asking.clone(), false).await;
            self.expect_ending();
        }
        let Some(controller) = &self.controller else {
            return Ok(());
        };
        controller.notify(notice, start_turn).await?;
        Ok(())
    }

    /// Opens the live session if there is none, on the conversation kept.
    async fn ensure_controller(&mut self) -> anyhow::Result<()> {
        if self.controller.is_none() {
            let model = self.model_config()?;
            self.controller = Some(self.open_controller(model).await?);
        }
        Ok(())
    }

    /// `/goal ...`: hands the command to the session. At rest the answer is
    /// the session's own (the goal's announcement and its end); a command
    /// while a turn runs only changes what follows it.
    pub(super) async fn goal_command(&mut self, command: GoalCommand) {
        // A thread has one driver (DRV-2): while a loop drives it, a goal is
        // refused.
        if self.loops.drives() && matches!(command, GoalCommand::Set { .. } | GoalCommand::Resume) {
            self.reply("A loop drives this conversation; pause or close it first.")
                .await;
            return;
        }
        // The same goal asked for again - the server repeating the request a
        // stopped host was working on, or the person - continues it instead
        // of starting it over.
        let command = match (&command, &self.goal) {
            (GoalCommand::Set { objective, .. }, Some(kept))
                if kept.objective == objective.trim()
                    && (kept.status.is_resumable() || kept.status.is_active()) =>
            {
                GoalCommand::Resume
            }
            _ => command,
        };
        if let Err(e) = self.ensure_controller().await {
            self.fail(&format!("{e:#}")).await;
            return;
        }
        let at_rest = !self.working;
        if at_rest {
            // The goal's first turn is this input's answer: its tool calls
            // ask for permission as it, as any message's turn does.
            self.start_turn(self.asking.clone(), self.asking_every_tool)
                .await;
            self.state(SessionState::Running).await;
            self.expect_ending();
        }
        let Some(controller) = &self.controller else {
            return;
        };
        match controller.goal(command, at_rest).await {
            // At rest the session answers it; during a turn the running
            // answer carries what the goal became, and this one says so.
            Ok(()) if at_rest => {}
            Ok(()) => {
                self.reply("The goal is changed; the running answer goes on.")
                    .await
            }
            Err(e) => self.fail(&format!("{e:#}")).await,
        }
    }

    /// The goal as it stands: the running session's, else the one kept for
    /// it (a session this run has not opened).
    pub(super) fn current_goal(&self) -> Option<Goal> {
        match &self.controller {
            Some(controller) => controller.current_goal(),
            None => self
                .goal
                .clone()
                .or_else(|| self.context.sessions.load_goal(self.id)),
        }
    }

    /// Keeps the goal the session announced, beside its conversation.
    pub(super) fn keep_goal(&mut self, goal: Option<Goal>) {
        if self.closed {
            return;
        }
        if let Err(e) = self.context.sessions.save_goal(self.id, goal.as_ref()) {
            tracing::warn!("session {}: could not keep its goal: {e:#}", self.id);
        }
        self.goal = goal;
    }
}
