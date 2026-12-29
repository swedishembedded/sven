// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What an ACP client is told of a running host: the pure part of the host
//! front. Everything the host handles ([`Observed`]) goes in; what to tell
//! the client comes out ([`Out`]). No I/O, so every rule here is tested by
//! feeding observations.
//!
//! The rules:
//!
//! * Only sessions the client opened (created or loaded) are reported in
//!   detail; a session that appears from elsewhere is announced once, so the
//!   client can list it.
//! * A turn started from elsewhere (the server's interface) shows its
//!   message as the person's, so the client sees the whole conversation. A
//!   turn this client started is not echoed back: while its message is being
//!   posted, inputs for that session are held until the server says which
//!   answer it opened.
//! * Every turn ends exactly once, with the reason, so a waiting prompt
//!   resolves; an end that comes before anyone waits is remembered.
//! * A call waiting for permission is put to the client, and withdrawn when
//!   a decision arrives from anywhere.

use std::collections::{HashMap, HashSet, VecDeque};

use sven_control::{ControlCommand, ControlEvent};
use sven_remote::Observed;
use sven_vocab::SessionEvent;
use uuid::Uuid;

/// How many ended turns are remembered for a prompt that asks late.
const ENDED_KEPT: usize = 256;

/// How a turn ended, as a prompt reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ending {
    Complete,
    Cancelled,
}

/// What to tell the client.
#[derive(Debug, Clone)]
pub(crate) enum Out {
    /// The person's message that started a turn from elsewhere.
    UserMessage {
        session: Uuid,
        text: String,
        answer: Option<String>,
    },
    /// One of a session's events, in order.
    Event {
        session: Uuid,
        event: SessionEvent,
        answer: Option<String>,
    },
    /// A call waits for a person's decision.
    Ask {
        session: Uuid,
        call_id: String,
        tool_name: String,
        args: serde_json::Value,
    },
    /// A call that waited was decided (here or elsewhere).
    Decided { session: Uuid, call_id: String },
    /// A session the client has not opened appeared; list again.
    SessionsChanged,
    /// The host's other news for the client: goals, slash commands,
    /// descriptions of calls, background jobs.
    Other {
        session: Option<Uuid>,
        event: ControlEvent,
    },
}

/// A message the server asked the host to answer, held while this client's
/// own message to the same session is being posted.
#[derive(Debug, Clone)]
struct HeldInput {
    text: String,
    answer: Option<String>,
}

#[derive(Default)]
pub(crate) struct Watch {
    open: HashSet<Uuid>,
    known: HashSet<Uuid>,
    /// Sessions this client is posting a message to, with the inputs held
    /// meanwhile.
    posting: HashMap<Uuid, Vec<HeldInput>>,
    /// The answers this client's own messages opened.
    ours: VecDeque<String>,
    /// Turns that ended, latest last.
    ended: VecDeque<(String, Ending)>,
    /// Calls waiting for a decision, per session.
    waiting: HashMap<Uuid, HashSet<String>>,
    /// The turns seen running in sessions the client opened, by answer,
    /// whichever surface started them.
    running: HashMap<Uuid, HashSet<String>>,
}

impl Watch {
    /// The client opened `session`: report it in detail from now on.
    pub(crate) fn open(&mut self, session: Uuid) {
        self.open.insert(session);
        self.known.insert(session);
    }

    /// The sessions the client opened.
    pub(crate) fn open_sessions(&self) -> Vec<Uuid> {
        self.open.iter().copied().collect()
    }

    /// Sessions the client already knows of (listed), so their appearance is
    /// no news.
    pub(crate) fn know(&mut self, sessions: impl IntoIterator<Item = Uuid>) {
        self.known.extend(sessions);
    }

    /// This client starts posting a message to `session`.
    pub(crate) fn posting(&mut self, session: Uuid) {
        self.posting.entry(session).or_default();
    }

    /// The post to `session` is done; `answer` is the answer the server
    /// opened for it (none: the post failed, or the server did not say).
    /// Releases what was held: everything but this client's own input.
    pub(crate) fn posted(&mut self, session: Uuid, answer: Option<&str>) -> Vec<Out> {
        if let Some(answer) = answer {
            self.ours.push_back(answer.to_string());
            if self.ours.len() > ENDED_KEPT {
                self.ours.pop_front();
            }
        }
        let held = self.posting.remove(&session).unwrap_or_default();
        held.into_iter()
            .filter(|input| input.answer.as_deref() != answer || answer.is_none())
            .map(|input| Out::UserMessage {
                session,
                text: input.text,
                answer: input.answer,
            })
            .collect()
    }

    /// Whether a turn runs in `session`, an open one, that this client has
    /// seen begin: one any surface started.
    #[must_use]
    pub(crate) fn turn_runs(&self, session: Uuid) -> bool {
        self.running.get(&session).is_some_and(|a| !a.is_empty())
    }

    fn turn_began(&mut self, session: Uuid, answer: &str) {
        if self.open.contains(&session) && !self.ended.iter().any(|(id, _)| id == answer) {
            self.running
                .entry(session)
                .or_default()
                .insert(answer.to_string());
        }
    }

    /// How turn `answer` ended, if it has.
    #[must_use]
    pub(crate) fn ending(&self, answer: &str) -> Option<Ending> {
        self.ended
            .iter()
            .rev()
            .find(|(id, _)| id == answer)
            .map(|(_, ending)| *ending)
    }

    /// What to tell the client of `observed`.
    pub(crate) fn observe(&mut self, observed: Observed) -> Vec<Out> {
        match observed {
            Observed::Command(command) => self.command(command),
            Observed::Event(event) => self.event(event),
            // The journal is followed apart (`loops`).
            Observed::Journal { .. } => Vec::new(),
        }
    }

    fn command(&mut self, command: ControlCommand) -> Vec<Out> {
        match command {
            ControlCommand::NewSession { id, .. } => self.appeared(id),
            ControlCommand::SendInput {
                session_id,
                text,
                answer_id,
                steer,
                ..
            } => {
                let mut out = self.appeared(session_id);
                if let (false, Some(answer)) = (steer, &answer_id) {
                    self.turn_began(session_id, answer);
                }
                if !self.open.contains(&session_id) {
                    return out;
                }
                if answer_id
                    .as_ref()
                    .is_some_and(|a| self.ours.iter().any(|o| o == a))
                {
                    return out;
                }
                if let Some(held) = self.posting.get_mut(&session_id) {
                    held.push(HeldInput {
                        text,
                        answer: answer_id,
                    });
                    return out;
                }
                out.push(Out::UserMessage {
                    session: session_id,
                    text,
                    answer: answer_id,
                });
                out
            }
            ControlCommand::ApproveTool {
                session_id,
                call_id,
            }
            | ControlCommand::DenyTool {
                session_id,
                call_id,
                ..
            } => self.decided(session_id, &call_id),
            _ => Vec::new(),
        }
    }

    fn event(&mut self, event: ControlEvent) -> Vec<Out> {
        match event {
            ControlEvent::Session {
                session_id,
                event,
                answer_id,
                ..
            } => {
                let ending = match &event {
                    SessionEvent::TurnComplete => Some(Ending::Complete),
                    SessionEvent::Aborted { .. } => Some(Ending::Cancelled),
                    _ => None,
                };
                if let (Some(ending), Some(answer)) = (ending, &answer_id) {
                    self.ended.push_back((answer.clone(), ending));
                    if self.ended.len() > ENDED_KEPT {
                        self.ended.pop_front();
                    }
                    // A turn that ended leaves nothing waiting.
                    self.waiting.remove(&session_id);
                    if let Some(answers) = self.running.get_mut(&session_id) {
                        answers.remove(answer);
                        if answers.is_empty() {
                            self.running.remove(&session_id);
                        }
                    }
                } else if let Some(answer) = &answer_id {
                    self.turn_began(session_id, answer);
                }
                if !self.open.contains(&session_id) {
                    return self.appeared(session_id);
                }
                vec![Out::Event {
                    session: session_id,
                    event,
                    answer: answer_id,
                }]
            }
            ControlEvent::ToolNeedsApproval {
                session_id,
                call_id,
                tool_name,
                args,
                ..
            } => {
                self.waiting
                    .entry(session_id)
                    .or_default()
                    .insert(call_id.clone());
                if !self.open.contains(&session_id) {
                    return self.appeared(session_id);
                }
                vec![Out::Ask {
                    session: session_id,
                    call_id,
                    tool_name,
                    args,
                }]
            }
            other => {
                let session = session_of(&other);
                if session.is_some_and(|s| !self.open.contains(&s)) {
                    return Vec::new();
                }
                vec![Out::Other {
                    session,
                    event: other,
                }]
            }
        }
    }

    /// A decision on `call_id` arrived; withdraw the question if it waited.
    pub(crate) fn decided(&mut self, session: Uuid, call_id: &str) -> Vec<Out> {
        let was_waiting = self
            .waiting
            .get_mut(&session)
            .is_some_and(|calls| calls.remove(call_id));
        if was_waiting && self.open.contains(&session) {
            vec![Out::Decided {
                session,
                call_id: call_id.to_string(),
            }]
        } else {
            Vec::new()
        }
    }

    fn appeared(&mut self, session: Uuid) -> Vec<Out> {
        if self.known.insert(session) {
            vec![Out::SessionsChanged]
        } else {
            Vec::new()
        }
    }
}

fn session_of(event: &ControlEvent) -> Option<Uuid> {
    match event {
        ControlEvent::ToolCallDescribed { session_id, .. }
        | ControlEvent::SessionState { session_id, .. }
        | ControlEvent::Goal { session_id, .. }
        | ControlEvent::JobEnded { session_id, .. }
        | ControlEvent::History { session_id, .. } => Some(*session_id),
        _ => None,
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
