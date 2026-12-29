// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A run's rests: Blocked until a person decides (BLK-1, UNB-1), and Paused
//! at a boundary until a person resumes (PLY-6 to PLY-8).
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::Value;
use sven_hsm::{Context, Event, Reaction};
use sven_vocab::goal::bounded;
use sven_vocab::loop_calls::STOPPED_BY_YOU;
use sven_vocab::loop_plan::PromptKind;
use sven_vocab::Resolution;

use super::{attempt_key, ConversationTurn, INPUTS};
use crate::machine::HarnessMachine;
use crate::run::{BlockedStep, HarnessRunState, Inflight, TraceRecord, Waiting};
use crate::state::HarnessState;

impl HarnessMachine {
    // ── Blocked ─────────────────────────────────────────────────────────

    /// The step cannot go on without a person: the run rests (BLK-1).
    pub(in crate::machine) fn block_step(
        &mut self,
        run: &mut HarnessRunState,
        step: &str,
        reason: &str,
        evidence: &str,
        needs: &[String],
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let task = self.plan().task_of(step).map(str::to_string);
        let item = self.item_of(run, task.as_deref());
        let attempt = run
            .attempts
            .get(&attempt_key(task.as_deref(), item.as_deref()))
            .copied()
            .unwrap_or(1)
            .max(1);
        let evidence = bounded(evidence, sven_vocab::goal::MAX_REPORT_FIELD_CHARS);
        run.trace.push(TraceRecord::Blocked {
            step: task.clone().unwrap_or_else(|| step.to_string()),
            task: task.clone(),
            item: item.clone(),
            attempt,
            reason: reason.to_string(),
            evidence: evidence.clone(),
            needs: needs.to_vec(),
        });
        run.blocked = Some(BlockedStep {
            step: step.to_string(),
            task,
            item,
            reason: reason.to_string(),
            evidence,
            needs: needs.to_vec(),
        });
        run.conv = None;
        run.agent = None;
        run.goal = None;
        run.inflight = Some(Inflight {
            step: step.to_string(),
            call_id: None,
        });
        run.awaiting = Some(Waiting::Person);
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::Blocked,
            effects: Vec::new(),
            rationale: format!("step `{step}` is blocked: {reason}"),
        }
    }

    /// A `fail` step of a run driven from a conversation: the run rests
    /// Blocked where a run of its own would end (BLK-1).
    pub(in crate::machine) fn block_at_failure(
        &mut self,
        run: &mut HarnessRunState,
        step: &str,
        message: &str,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let evidence = self.latest_check_output(run, step);
        self.block_step(run, step, message, &evidence, &[], ctx)
    }

    /// The output of the check that failed last in the task of `step`.
    fn latest_check_output(&self, run: &HarnessRunState, step: &str) -> String {
        let Some(task) = self.plan().task_of(step) else {
            return String::new();
        };
        run.trace
            .iter()
            .rev()
            .find_map(|record| match record {
                TraceRecord::GateEvaluated { step: gate, .. }
                    if self.plan().task_of(gate) == Some(task) =>
                {
                    run.steps.get(gate).map(|s| {
                        let stderr = s.value.get("stderr").and_then(Value::as_str).unwrap_or("");
                        let stdout = s.value.get("stdout").and_then(Value::as_str).unwrap_or("");
                        format!("{stdout}{stderr}")
                    })
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    /// A turn that failed for a reason outside the step (BLK-1).
    pub(in crate::machine) fn conversation_turn_failed(
        &mut self,
        run: &mut HarnessRunState,
        error: &str,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(turn) = run.conv.take() else {
            return self.fail_now(run, "side_effect_failed", error, ctx);
        };
        if run.stopping {
            let step = turn.step.clone();
            return self.block_stopped(run, &step, error, ctx);
        }
        if self.restarts_interrupted(error) {
            // The host restarted (or paused hard) in the turn: the step's
            // turns are in the thread, so it goes on, not from nothing
            // (PLY-8).
            return self.resume_prompt(run, turn, ctx);
        }
        let reason = format!("the turn failed: {}", bounded(error, 300));
        let step = turn.step.clone();
        self.block_step(run, &step, &reason, error, &[], ctx)
    }

    /// A person's decision on a Blocked step (UNB-1). `true` in the answer's
    /// second place when the machine was Blocked.
    pub(in crate::machine) fn resolve_blocked(
        &mut self,
        run: &mut HarnessRunState,
        payload: &Value,
        ctx: &mut Context,
    ) -> Option<Reaction<HarnessState>> {
        let blocked = run.blocked.clone()?;
        let decision = payload
            .get("decision")
            .and_then(|d| serde_json::from_value::<Resolution>(d.clone()).ok())?;
        let named = payload.get("task").and_then(Value::as_str);
        if named != blocked.task.as_deref().or(Some(INPUTS)) {
            return Some(Reaction::Ignored);
        }
        let by = payload
            .get("by")
            .and_then(Value::as_str)
            .map(str::to_string);
        if blocked.step == INPUTS {
            if decision != Resolution::Redo {
                return Some(Reaction::Ignored);
            }
            run.blocked = None;
            run.awaiting = None;
            run.inflight = None;
            run.trace.push(TraceRecord::Unblocked {
                task: blocked.task,
                decision,
                by,
            });
            return Some(
                self.fill_inputs_turn(run, ctx)
                    .unwrap_or_else(|| self.walk_to_entry(run, ctx)),
            );
        }
        let plan = self.plan();
        let task = blocked.task.clone().unwrap_or_default();
        let next = match decision {
            Resolution::Redo => plan
                .task_entry(&task)
                .map(str::to_string)
                .or_else(|| Some(blocked.step.clone())),
            Resolution::Done | Resolution::Skip => plan.task_exit(&task).map(str::to_string),
        };
        let next = next?;
        run.blocked = None;
        run.awaiting = None;
        run.inflight = None;
        run.conv = None;
        run.trace.push(TraceRecord::Unblocked {
            task: blocked.task,
            decision,
            by,
        });
        Some(self.walk_to(run, &next, ctx))
    }

    fn walk_to_entry(
        &mut self,
        run: &mut HarnessRunState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let entry = self.plan().entry.clone();
        self.walk_to(run, &entry, ctx)
    }

    // ── pause and resume ────────────────────────────────────────────────

    /// The person paused the loop: it rests at the next boundary, after the
    /// turn or command in flight ends (PLY-6).
    pub(in crate::machine) fn on_loop_pause(
        &mut self,
        state: HarnessState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        if matches!(state, HarnessState::Blocked | HarnessState::Paused) {
            return Reaction::Ignored;
        }
        let mut run = self.run_state(ctx);
        run.pausing = true;
        run.store(ctx);
        Reaction::handled()
    }

    /// The person stopped the step whose turn is in flight (UNB-3): when that
    /// turn ends, however it ends, the step rests Blocked. A stop with no
    /// conversation turn in flight (a command runs, the run rests) changes
    /// nothing; there is no turn to end.
    pub(in crate::machine) fn on_loop_stop(
        &mut self,
        state: HarnessState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let mut run = self.run_state(ctx);
        if state != HarnessState::WaitingForModel || run.conv.is_none() {
            return Reaction::Ignored;
        }
        run.stopping = true;
        run.store(ctx);
        Reaction::handled()
    }

    /// The turn the person's stop was waiting for ended: the step is Blocked
    /// as "stopped by you". What the turn said or reported decides nothing.
    pub(super) fn block_stopped(
        &mut self,
        run: &mut HarnessRunState,
        step: &str,
        evidence: &str,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        run.stopping = false;
        // The person's stop is the silence they asked for.
        run.pausing = false;
        self.block_step(run, step, STOPPED_BY_YOU, evidence, &[], ctx)
    }

    /// Rests the run at the step the walk points at.
    pub(in crate::machine) fn rest_paused(
        &mut self,
        run: &mut HarnessRunState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        run.trace.push(TraceRecord::Paused {
            step: run.current.clone(),
        });
        run.awaiting = Some(Waiting::Person);
        run.inflight = None;
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::Paused,
            effects: Vec::new(),
            rationale: "a person paused the loop".into(),
        }
    }

    /// Rests the run in the middle of a message step: its next prompt waits
    /// for the resume (PLY-8).
    pub(super) fn rest_paused_in_step(
        &mut self,
        run: &mut HarnessRunState,
        turn: ConversationTurn,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        run.current.clone_from(&turn.step);
        run.conv = Some(turn);
        self.rest_paused(run, ctx)
    }

    /// The paused run goes on: a message step in the middle of its turns gets
    /// a resume prompt; otherwise the walk goes on at the step it rests at.
    pub(in crate::machine) fn on_paused(
        &mut self,
        event: &Event,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let resumes = match event {
            Event::UserMessage { .. } => true,
            Event::Internal(sven_hsm::event::InternalEvent::Custom { name, .. }) => {
                name == sven_vocab::loop_calls::LOOP_RESUME_SIGNAL
            }
            Event::UserCancelled => return self.cancel(ctx),
            _ => false,
        };
        if !resumes {
            return Reaction::Ignored;
        }
        let mut run = self.run_state(ctx);
        run.pausing = false;
        run.trace.push(TraceRecord::Resumed {
            step: run.current.clone(),
        });
        match run.conv.take() {
            Some(turn) => self.resume_prompt(&mut run, turn, ctx),
            None => {
                run.awaiting = None;
                self.execute_current(&mut run, ctx)
            }
        }
    }

    /// The resume prompt: the header and one line (PLY-8).
    fn resume_prompt(
        &mut self,
        run: &mut HarnessRunState,
        mut turn: ConversationTurn,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(step) = self.plan().step(&turn.step).cloned() else {
            return self.fail_now(run, "unknown_step", "a resumed step vanished", ctx);
        };
        turn.kind = PromptKind::Resume;
        turn.asks = 0;
        let decoding = self.step_decoding(run, &step);
        self.send_turn(
            run,
            turn,
            "The loop was paused and continues with this step.".to_string(),
            None,
            decoding,
            &step,
            ctx,
        )
    }

    /// The state a restored run rests in while the host's session holds no
    /// turn of it: waiting handlers that only `Blocked` and `Paused` need.
    pub(in crate::machine) fn on_blocked(
        &mut self,
        event: &Event,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        match event {
            Event::UserCancelled => self.cancel(ctx),
            _ => Reaction::Ignored,
        }
    }
}
