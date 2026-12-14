// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for correcting an autonomous
// agent run without stopping it, and for recording every correction, for
// its clients. If your team needs expertise in supervised agent runs then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! A person's messages to a headless run (`--control-socket`): taken while
//! it runs, handed to the turn running or sent as the next message, and
//! marked in the trajectory as the person's.
//!
//! A message sent while a turn runs steers it: the turn takes it at its next
//! safe point (`Steered`). One the turn ends without taking, and one sent
//! between turns, is the run's next message, ahead of the workflow's
//! remaining steps. The run ends only when no message waits.
//!
//! Each such user step carries `extra.sven.origin: "human"` and
//! `extra.sven.intervention`: `source` (`"control-socket"`), `delivery`
//! (`"steer"`, taken by the running turn, or `"message"`, sent as the next
//! message) and `sent_at` (when each message it holds arrived, RFC 3339).

use std::collections::VecDeque;
use std::path::Path;

use sven_machines::AgentEvent;
use sven_session_store::{Step, StepAssembler, StepQueue};

use crate::kernel_agent::TurnSteering;

use sven_frontend::control_socket::ServedSession;
#[cfg(unix)]
use sven_frontend::control_socket::{ControlServer, Intervention};

/// The person's message as the trajectory marks it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Mark {
    delivery: &'static str,
    sent_at: Vec<String>,
}

impl Mark {
    /// Marks the step just filed as this intervention.
    pub(super) fn label(&self, assembler: &mut StepAssembler) {
        assembler.label_last_step("human");
        assembler.annotate_last_step(
            "intervention",
            serde_json::json!({
                "source": "control-socket",
                "delivery": self.delivery,
                "sent_at": self.sent_at,
            }),
        );
    }
}

/// A message taken from the socket, with when it arrived.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Sent {
    text: String,
    sent_at: String,
}

/// The run's control socket, when it has one, and the messages it took.
pub(super) struct Interventions {
    #[cfg(unix)]
    server: Option<ControlServer>,
    steering: TurnSteering,
    /// Handed to the turn running, not yet taken by it.
    in_flight: VecDeque<Sent>,
    /// To be sent as the next messages.
    next: VecDeque<Sent>,
    /// A turn started and its end was not published yet.
    turn_open: bool,
}

impl Interventions {
    /// Serves the run on `socket` as `session`, when given a socket.
    ///
    /// # Errors
    ///
    /// The socket cannot be bound, or this platform has no Unix sockets.
    pub(super) fn serve(
        socket: Option<&Path>,
        session: ServedSession,
        steering: TurnSteering,
    ) -> anyhow::Result<Self> {
        #[cfg(unix)]
        let server = socket
            .map(|path| ControlServer::bind(path, session))
            .transpose()?;
        #[cfg(not(unix))]
        if socket.is_some() {
            let _ = session;
            anyhow::bail!("--control-socket needs Unix sockets, which this platform lacks");
        }
        Ok(Self {
            #[cfg(unix)]
            server,
            steering,
            in_flight: VecDeque::new(),
            next: VecDeque::new(),
            turn_open: false,
        })
    }

    /// The next message a client sent; never, without a socket. Cancel-safe.
    pub(super) async fn recv(&mut self) -> Sent {
        #[cfg(unix)]
        if let Some(server) = &mut self.server {
            if let Some(sent) = server.recv().await {
                return sent.into();
            }
        }
        std::future::pending().await
    }

    /// Takes `sent` while a turn runs: handed to the turn to steer it, or,
    /// when the turn cannot take it now, sent as the next message.
    pub(super) fn steer(&mut self, sent: Sent) {
        if self.steering.steer(sent.text.clone()) {
            self.in_flight.push_back(sent);
        } else {
            self.next.push_back(sent);
        }
    }

    /// Tells every client about `event` of the run.
    pub(super) fn publish(&mut self, event: &AgentEvent) {
        if matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. }) {
            self.turn_open = false;
        }
        #[cfg(unix)]
        if let Some(server) = &self.server {
            server.publish(event);
        }
    }

    /// The turn took steering messages: `delivered` is what it took. The
    /// mark for the user step it becomes, when they were sent here.
    pub(super) fn steered(&mut self, delivered: &str) -> Option<Mark> {
        let taken = take_delivered(&mut self.in_flight, delivered);
        (!taken.is_empty()).then(|| Mark {
            delivery: "steer",
            sent_at: taken.into_iter().map(|s| s.sent_at).collect(),
        })
    }

    /// A turn starts on `prompt`, filed as the last step; `mark` says it is
    /// a person's message sent here.
    pub(super) fn turn_started(
        &mut self,
        prompt: &str,
        mark: Option<&Mark>,
        assembler: &mut StepAssembler,
    ) {
        if let Some(mark) = mark {
            mark.label(assembler);
        }
        self.turn_open = true;
        self.steering.begin();
        #[cfg(unix)]
        if let Some(server) = &self.server {
            server.turn_started(prompt);
        }
        #[cfg(not(unix))]
        let _ = prompt;
    }

    /// The step's turn is over: what it never took is sent next, and
    /// clients learn it ended even when it ended without an event of its own
    /// (a cached answer, a failure).
    pub(super) fn turn_ended(&mut self) {
        self.steering.ended();
        while let Some(sent) = self.in_flight.pop_back() {
            self.next.push_front(sent);
        }
        if self.turn_open {
            self.publish(&AgentEvent::TurnComplete);
        }
    }

    /// The run's next step: a person's message first, then the workflow's.
    /// `None` ends the run, which happens only when no message waits; from
    /// then on the socket refuses messages.
    pub(super) fn next_step(&mut self, queue: &mut StepQueue) -> Option<(Step, Option<Mark>)> {
        loop {
            self.take_waiting();
            if let Some(sent) = self.next.pop_front() {
                let step = Step {
                    label: None,
                    content: sent.text,
                    options: Default::default(),
                };
                let mark = Mark {
                    delivery: "message",
                    sent_at: vec![sent.sent_at],
                };
                return Some((step, Some(mark)));
            }
            if let Some(step) = queue.pop() {
                return Some((step, None));
            }
            if self.close_if_idle() {
                return None;
            }
        }
    }

    /// Moves the messages clients sent since the last look to the next ones.
    fn take_waiting(&mut self) {
        #[cfg(unix)]
        if let Some(server) = &mut self.server {
            while let Some(sent) = server.try_recv() {
                self.next.push_back(sent.into());
            }
        }
    }

    /// Ends the run's input unless a message waits (see
    /// [`ControlServer::close_if_idle`]); `true` without a socket.
    fn close_if_idle(&mut self) -> bool {
        #[cfg(unix)]
        if let Some(server) = &mut self.server {
            return server.close_if_idle();
        }
        true
    }
}

/// The session id a run's control socket names: the trajectory's own
/// session id when it is a UUID, otherwise the UUID it names (version 5),
/// so a run that continues a trajectory serves the same id again.
pub(super) fn control_session_id(trajectory_session_id: &str) -> uuid::Uuid {
    uuid::Uuid::parse_str(trajectory_session_id).unwrap_or_else(|_| {
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, trajectory_session_id.as_bytes())
    })
}

#[cfg(unix)]
impl From<Intervention> for Sent {
    fn from(intervention: Intervention) -> Self {
        Self {
            text: intervention.text,
            sent_at: intervention.sent_at.to_rfc3339(),
        }
    }
}

/// Takes from the front of `in_flight` the messages the turn delivered as
/// `delivered`: the kernel joins the trimmed texts it takes at one safe
/// point with a blank line. When no prefix matches, every message in flight
/// is taken, since the turn took them all.
fn take_delivered(in_flight: &mut VecDeque<Sent>, delivered: &str) -> Vec<Sent> {
    let mut joined = String::new();
    for (count, sent) in in_flight.iter().enumerate() {
        let text = sent.text.trim();
        if text.is_empty() {
            continue;
        }
        if !joined.is_empty() {
            joined.push_str("\n\n");
        }
        joined.push_str(text);
        if joined == delivered {
            return in_flight.drain(..=count).collect();
        }
    }
    in_flight.drain(..).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(text: &str) -> Sent {
        Sent {
            text: text.into(),
            sent_at: format!("at {text}"),
        }
    }

    /// The messages a turn took at one safe point are the ones its
    /// `Steered` text joins; a message sent after that point stays in
    /// flight for the next one.
    #[test]
    fn a_steered_turn_takes_the_messages_it_delivered() {
        let mut in_flight: VecDeque<_> = [sent(" one "), sent("two"), sent("three")].into();
        let taken = take_delivered(&mut in_flight, "one\n\ntwo");
        assert_eq!(taken, [sent(" one "), sent("two")]);
        assert_eq!(in_flight, [sent("three")]);
    }

    /// A message the turn never took is the next message, ahead of the
    /// workflow's steps, and marked as the person's.
    #[tokio::test]
    async fn a_message_the_turn_never_took_is_sent_next() {
        let session = ServedSession {
            id: uuid::Uuid::new_v4(),
            mode: sven_vocab::AgentMode::Agent,
            working_dir: None,
        };
        let mut interventions =
            Interventions::serve(None, session, TurnSteering::default()).unwrap();
        interventions.in_flight.push_back(sent("use main"));
        interventions.turn_ended();
        let mut queue = StepQueue::from(vec![Step {
            label: None,
            content: "the workflow's next step".into(),
            options: Default::default(),
        }]);

        let (step, mark) = interventions.next_step(&mut queue).unwrap();
        assert_eq!(step.content, "use main");
        assert_eq!(
            mark,
            Some(Mark {
                delivery: "message",
                sent_at: vec!["at use main".into()]
            })
        );
        let (step, mark) = interventions.next_step(&mut queue).unwrap();
        assert_eq!(
            (step.content.as_str(), mark),
            ("the workflow's next step", None)
        );
        assert!(interventions.next_step(&mut queue).is_none());
    }

    /// A trajectory session id that is not a UUID still names one session.
    #[test]
    fn the_control_session_id_is_stable_for_a_trajectory() {
        let id = uuid::Uuid::new_v4();
        assert_eq!(control_session_id(&id.to_string()), id);
        assert_eq!(control_session_id("trace"), control_session_id("trace"));
        assert_ne!(control_session_id("trace"), control_session_id("other"));
    }
}
