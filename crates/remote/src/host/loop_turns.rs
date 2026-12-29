// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent follow a
// plan inside the conversation a person works in, for its clients. If your
// team needs expertise in remotely driven agent sessions then you can
// procure our services by sending an email to info@swedishembedded.com.

//! The turn executor of a conversation's loop on this host (SL-SPEC-014
//! SCX-7): the turns of the loop's `conversation` steps are taken by the
//! conversation's own session.
//!
//! The loop's run lives in a task of its own; the session lives in the
//! conversation's actor. A prompt of the loop reaches the actor as a request
//! and goes into the session as a host notice that starts a turn, through the
//! path every notice takes: held while a turn runs, told when it ends, after
//! the messages the person queued meanwhile, so the person goes first
//! (STR-2). When the turn ends the actor answers the request with what the
//! model said it did: the loop calls its tool accepted, and how the turn
//! stopped.

use std::sync::Arc;

use async_trait::async_trait;
use sven_bootstrap::ConversationTurns;
use sven_vocab::loop_calls::{loop_prompt_notice, TurnEnd, PERSON_WROTE};
use sven_vocab::loop_plan::MessageOrigin;
use sven_vocab::{Notice, TurnRequest};
use tokio::sync::{mpsc, oneshot};

use super::loops::{LoopHost, LoopSeat};
use sven_machines::AgentEvent;

/// A loop prompt waiting to be given to the session, and where its answer
/// goes.
pub(super) struct LoopTurnRequest {
    notice: Notice,
    reply: oneshot::Sender<Result<TurnEnd, String>>,
}

/// The turn the session is taking for the loop, until its end.
pub(super) struct InFlight {
    reply: oneshot::Sender<Result<TurnEnd, String>>,
    /// The step the prompt of this turn names (the task, as the plan does).
    step: String,
    /// The model's words since its last tool call.
    text: String,
    acted: bool,
    failure: Option<String>,
}

/// What a run of this conversation takes its turns with.
struct HostTurns {
    requests: mpsc::UnboundedSender<LoopTurnRequest>,
    run: String,
    wrote: Arc<std::sync::atomic::AtomicBool>,
}

/// What a conversation gives each run that drives it: the way to ask its
/// session for a turn, and the desk the model's `report` and `fill` calls
/// are answered at.
#[derive(Clone)]
pub(super) struct TurnSource {
    pub(super) requests: mpsc::UnboundedSender<LoopTurnRequest>,
    pub(super) wrote: Arc<std::sync::atomic::AtomicBool>,
    pub(super) desk: Arc<sven_harness_runtime::LoopDesk>,
}

impl TurnSource {
    /// The turn executor of `run`, whose plan is `plan`: the desk opens for
    /// it.
    pub(super) fn for_run(
        &self,
        run: &str,
        plan: &sven_harness_spec::HarnessPlan,
    ) -> Arc<dyn ConversationTurns> {
        self.desk.open(plan);
        Arc::new(HostTurns {
            requests: self.requests.clone(),
            run: run.to_string(),
            wrote: Arc::clone(&self.wrote),
        })
    }
}

#[async_trait]
impl ConversationTurns for HostTurns {
    async fn take_turn(&self, request: &TurnRequest) -> Result<TurnEnd, String> {
        let instruction = if self.wrote.swap(false, std::sync::atomic::Ordering::SeqCst) {
            format!("{PERSON_WROTE}\n\n{}", request.instruction)
        } else {
            request.instruction.clone()
        };
        let notice = loop_prompt_notice(request, &self.run, instruction)?;
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(LoopTurnRequest { notice, reply })
            .map_err(|_| "the conversation has ended".to_string())?;
        answer
            .await
            .map_err(|_| "the conversation ended before the turn did".to_string())?
    }
}

/// The loop's turns on the conversation's own session.
#[async_trait]
pub(in crate::host) trait Turning: LoopSeat {
    /// The loop asks for a turn: its prompt goes to the session as a notice
    /// that starts one. A notice that arrives while a turn runs is held and
    /// told when it ends, after the person's queued messages.
    async fn loop_turn_requested(&mut self, request: LoopTurnRequest) {
        let LoopTurnRequest { notice, reply } = request;
        let step = match &notice.origin {
            Some(MessageOrigin::Loop { step, .. }) => step.clone(),
            _ => String::new(),
        };
        if self.loops().turn.is_some() || self.loops().turn_next.is_some() {
            let _ = reply.send(Err(
                "the loop asked for a turn while one was in flight".into()
            ));
            return;
        }
        self.loops_mut().turn_next = Some(InFlight {
            reply,
            step,
            text: String::new(),
            acted: false,
            failure: None,
        });
        self.start_loop_turn(notice).await;
    }
}

impl<T: LoopSeat> Turning for T {}

impl LoopHost {
    /// The step whose loop prompt the running turn answers, while one runs.
    pub(super) fn loop_turn_step(&self) -> Option<&str> {
        self.turn.as_ref().map(|turn| turn.step.as_str())
    }

    /// Watches the session's events for the loop's turn: what the model said
    /// last, and whether it called a tool of its own.
    pub(super) fn note_turn(&mut self, event: &AgentEvent) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        match event {
            AgentEvent::TextComplete(text) => turn.text.clone_from(text),
            AgentEvent::ToolCallStarted(call) => {
                turn.text.clear();
                turn.acted |= call.name != "loop";
            }
            AgentEvent::Error(message) => {
                turn.failure.get_or_insert_with(|| message.clone());
            }
            _ => {}
        }
    }

    /// The turn the loop asked for never started (the session is gone or
    /// failed to open): the desk's turn ends and the machine is told why, so
    /// its step blocks with the reason instead of waiting for a turn.
    pub(super) fn abandon_turn(&mut self, why: &str) {
        let _ = self.desk.end_turn();
        if let Some(turn) = self.turn.take() {
            let _ = turn.reply.send(Err(why.to_string()));
        }
    }

    /// The turn the loop asked for ended: the machine is told how. A person's
    /// stop of the turn also pauses the loop (PLY-6): they asked for silence.
    pub(super) fn settle_turn(&mut self, stopped: bool) {
        // The desk's turn ends whether or not the host tracked one: a turn
        // left open at the desk would take a person's later call for a loop's.
        let calls = self.desk.end_turn();
        let Some(turn) = self.turn.take() else {
            return;
        };
        // A person's "Stop here" ends the turn too, but blocks the step
        // instead of pausing the loop (UNB-3).
        let step_stopped = self.take_step_stop();
        if stopped && !step_stopped {
            self.pause_run();
        }
        let outcome = match turn.failure {
            Some(why) if !stopped => Err(why),
            _ => Ok(TurnEnd {
                text: turn.text,
                stop: if stopped { "aborted" } else { "concluded" }.to_string(),
                acted: turn.acted,
                calls,
            }),
        };
        let _ = turn.reply.send(outcome);
    }
}
