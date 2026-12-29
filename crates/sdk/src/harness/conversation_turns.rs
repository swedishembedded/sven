// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The turn executor of an SDK agent (SL-SPEC-014 SCX-7): a harness run's
//! `conversation` steps take their turns on a live [`Agent`], as the next
//! turns of its conversation.
//!
//! Each prompt of the loop is a host notice that starts a turn, so the agent
//! reads it as the loop's words and the turn has the origin `Loop`: it has no
//! authority of a person. The agent's `loop` tool answers the model's
//! `report` and `fill` calls at the run's [`LoopDesk`], and the turn's end
//! carries the accepted ones to the machine.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in embeddable agent
//! sessions then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use async_trait::async_trait;
use sven_bootstrap::{ConversationTurns, PersonFirst};
use sven_harness_runtime::LoopDesk;
use sven_vocab::loop_calls::TurnEnd;
use sven_vocab::loop_plan::MessageOrigin;
use sven_vocab::{Notice, TurnRequest};
use tokio::sync::Mutex;

use super::HarnessRun;
use crate::{Agent, RunConclusion, RunOptions};

/// Takes a run's `conversation` turns on an [`Agent`].
pub struct AgentTurns {
    agent: Arc<Mutex<Agent>>,
    desk: Arc<LoopDesk>,
    run: String,
    /// The person's messages go before the loop's next prompt (STR-2).
    person: Arc<PersonFirst>,
}

impl AgentTurns {
    /// The turn executor that serves `run` on `agent`: the agent's turns are
    /// the run's, and its `loop` tool answers at the run's desk.
    pub async fn for_run(agent: Arc<Mutex<Agent>>, run: &HarnessRun) -> Self {
        Self::open(agent, &run.plan, run.run_id().to_string()).await
    }

    /// The turn executor of the run `run_id` of `plan`, on `agent`.
    pub(super) async fn open(
        agent: Arc<Mutex<Agent>>,
        plan: &sven_harness_spec::HarnessPlan,
        run_id: String,
    ) -> Self {
        let desk = Arc::new(LoopDesk::new());
        desk.open(plan);
        agent.lock().await.drive_with(Arc::clone(&desk));
        Self {
            agent,
            desk,
            run: run_id,
            person: Arc::default(),
        }
    }

    /// Sends the person's `text` to the agent while the loop runs (STR-1,
    /// STR-2): it is answered after the turn in flight ends and before the
    /// loop's next prompt, which then says that the person wrote.
    ///
    /// # Errors
    ///
    /// As [`Agent::send`].
    pub async fn send_person(&self, text: &str) -> Result<crate::RunOutcome, crate::CallError> {
        let _waits = self.person.waits();
        self.agent.lock().await.send(text).await
    }
}

impl Drop for AgentTurns {
    fn drop(&mut self) {
        self.desk.close();
    }
}

#[async_trait]
impl ConversationTurns for AgentTurns {
    async fn take_turn(&self, request: &TurnRequest) -> Result<TurnEnd, String> {
        let turn = request
            .loop_turn
            .clone()
            .ok_or("a conversation turn names no step")?;
        let origin = MessageOrigin::Loop {
            run: self.run.clone(),
            step: turn.step,
            item: turn.item,
            attempt: turn.attempt,
            turn: turn.turn,
            prompt: turn.prompt,
        };
        self.person.until_quiet().await;
        let instruction = if self.person.take_wrote() {
            format!(
                "{}\n\n{}",
                sven_vocab::loop_calls::PERSON_WROTE,
                request.instruction
            )
        } else {
            request.instruction.clone()
        };
        let mut notice = Notice::loop_prompt(instruction, origin).map_err(|e| e.to_string())?;
        if !request.schema.is_null() {
            notice = notice.asking(&request.schema_name, request.schema.clone());
        }
        // The agent lock is held until the desk's turn has ended, so a
        // person's turn queued behind this one is never taken for a loop
        // turn; the guard ends the turn on every exit path.
        let mut agent = self.agent.lock().await;
        let turn = self.desk.turn();
        let outcome = agent
            .loop_turn(notice, RunOptions::default())
            .await
            .map_err(|e| e.to_string())?;
        let stop = match outcome.conclusion {
            RunConclusion::Success => "concluded",
            RunConclusion::StoppedWithoutConclusion => "stopped_without_conclusion",
            RunConclusion::BudgetExhausted => "output_truncated",
            other => return Err(format!("the turn ended {other:?}")),
        };
        let calls = turn.finish();
        drop(agent);
        Ok(TurnEnd {
            text: outcome.reply,
            stop: stop.to_string(),
            acted: outcome.tool_calls > 0,
            calls,
        })
    }
}

impl HarnessRun {
    /// Takes the turns of the run's `conversation` steps on `turns`: the
    /// conversation the run was started in (SL-SPEC-014 SCX-7). Without
    /// one such a step blocks the run with the reason.
    #[must_use]
    pub fn with_conversation_turns(mut self, turns: Arc<dyn ConversationTurns>) -> Self {
        self.conversation_turns = Some(turns);
        self
    }
}
