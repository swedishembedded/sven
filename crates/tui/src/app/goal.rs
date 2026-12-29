// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that keep working toward an
// objective until it is verifiably done for its clients. If your team needs
// expertise in supervised, long-running agent work then you can procure our
// services by sending an email to info@swedishembedded.com.
//! `/goal` in the terminal: the command goes to the session's kernel, its
//! answer (`GoalUpdated`) is kept on the session, which saves it with the
//! conversation, and a session opened again gets its goal back.

use sven_frontend::agent::AgentRequest;
use sven_machines::AgentEvent;
use sven_model::Message;
use sven_vocab::goal::{GoalCommand, GoalUpdate};

use crate::app::App;
use crate::chat::segment::ChatSegment;

impl App {
    /// Hands `command` to the active session's agent. At rest the command is
    /// an answer of its own and the session is busy until it ends
    /// (`TurnComplete`): at once for a command that starts no work, at the
    /// goal's end for one that does. While busy it only changes what
    /// follows, and ends nothing.
    pub(crate) fn goal_command(&mut self, command: GoalCommand) {
        let Some(tx) = self.agent.tx.clone() else {
            return;
        };
        if let GoalCommand::Set { objective, .. } = &command {
            if !self.agent.busy {
                self.chat
                    .push_segment(ChatSegment::Message(Message::user(format!(
                        "/goal {objective}"
                    ))));
                self.save_history_async();
                self.rerender_chat();
                self.scroll_to_bottom();
            }
        }
        let awaits_answer = !self.agent.busy;
        let request = AgentRequest::Goal {
            command,
            awaits_answer,
        };
        if self.agent.outbox.send(&tx, request).is_err() {
            self.agent.notice = Some("warning: the agent session has stopped".into());
            return;
        }
        if awaits_answer {
            self.agent.busy = true;
        }
    }

    /// `/report [note]`: the active session keeps the person's report for
    /// diagnosis.
    pub(crate) fn report(&mut self, note: String) {
        let Some(tx) = self.agent.tx.clone() else {
            return;
        };
        let idle = !self.agent.busy;
        if self
            .agent
            .outbox
            .send(&tx, AgentRequest::Report { note, idle })
            .is_err()
        {
            self.agent.notice = Some("warning: the agent session has stopped".into());
            return;
        }
        self.agent.notice = Some("reported: kept with the conversation for diagnosis".into());
    }

    /// `/share`: the active session is shared with the server the person is
    /// signed in to, from its first entry (SL-SPEC-004 TUI-33). The upload
    /// runs apart; a toast says how it ended.
    pub(crate) fn share(&mut self) {
        let Some(tx) = self.agent.tx.clone() else {
            return;
        };
        let (reply, answer) = tokio::sync::oneshot::channel();
        if self
            .agent
            .outbox
            .send(&tx, AgentRequest::Share { reply })
            .is_err()
        {
            self.agent.notice = Some("warning: the agent session has stopped".into());
            return;
        }
        self.agent.notice = Some("sharing: the session's history goes to the server".into());
        let Some(toast_tx) = self.toast_tx.clone() else {
            return;
        };
        tokio::spawn(async move {
            let toast = match answer.await {
                Ok(Ok(said)) => crate::ui::toast::Toast::success(said),
                Ok(Err(why)) => crate::ui::toast::Toast::error(format!("not shared: {why}")),
                Err(_) => {
                    crate::ui::toast::Toast::error("not shared: the agent session has stopped")
                }
            };
            let _ = toast_tx.send(toast).await;
        });
    }

    /// A person's request of the conversation's loop (SL-SPEC-014 TRM-4): it
    /// goes to the session's loop host, and a toast says how it ended (a
    /// refusal gives the host's reason). Nothing here waits.
    pub(crate) fn loop_request(&mut self, action: sven_frontend::LoopAction) {
        use crate::ui::toast::Toast;
        let Some(tx) = self.agent.tx.clone() else {
            return;
        };
        let saved = matches!(action, sven_frontend::LoopAction::Save { .. });
        let (reply, answer) = tokio::sync::oneshot::channel();
        if tx.try_send(AgentRequest::Loop { action, reply }).is_err() {
            self.ui
                .push_toast(Toast::error("the agent session is busy; try again"));
            return;
        }
        let Some(toast_tx) = self.toast_tx.clone() else {
            return;
        };
        tokio::spawn(async move {
            let toast = match answer.await {
                Ok(Ok(())) if saved => Some(Toast::success("saved")),
                Ok(Ok(())) => None,
                Ok(Err(why)) => Some(Toast::error(why)),
                Err(_) => Some(Toast::error("the agent session has stopped")),
            };
            if let Some(toast) = toast {
                let _ = toast_tx.send(toast).await;
            }
        });
    }

    /// The loop's main control, from where the work view is not in focus (the
    /// palette): play, pause or play again, as the pane offers it now.
    pub(crate) fn loop_play(&mut self) {
        use crate::ui::toast::Toast;
        let Some(pane) = self
            .active_snapshot()
            .and_then(|s| sven_interaction::loop_pane(s, crate::views::TERMINAL_CAPABILITIES))
        else {
            self.ui
                .push_toast(Toast::info("this conversation holds no loop"));
            return;
        };
        let main = &pane.header.main;
        if !main.available {
            let why = main
                .reason
                .clone()
                .unwrap_or_else(|| "not available now".into());
            self.ui.push_toast(Toast::info(why));
        } else if let Some(command) = crate::views::work_loop::main_command(main.action) {
            self.loop_request(command);
        }
    }

    /// `/goal` alone: the goal the active session last reported.
    pub(crate) fn show_goal(&mut self) {
        let goal = self
            .sessions
            .get(&self.sessions.active_id)
            .and_then(|entry| entry.goal.clone());
        self.show_notice(&sven_frontend::goal::describe(goal.as_ref()));
    }

    /// The active session's goal changed: keep it, say what happened, save.
    pub(crate) fn goal_updated(&mut self, update: GoalUpdate) {
        let active = self.sessions.active_id.clone();
        if let Some(entry) = self.sessions.get_mut(&active) {
            entry.apply_background_event(&AgentEvent::GoalUpdated(Box::new(update.clone())));
        }
        self.agent.notice = Some(format!("goal: {}", update.note));
        self.save_history_async();
    }

    /// The request that puts the active session's kept goal back into a
    /// freshly started agent, if it has one.
    pub(crate) fn restore_goal_request(&self) -> Option<AgentRequest> {
        let goal = self.sessions.get(&self.sessions.active_id)?.goal.clone()?;
        Some(AgentRequest::Goal {
            command: GoalCommand::Restore {
                goal: Box::new(goal),
            },
            awaits_answer: false,
        })
    }
}
