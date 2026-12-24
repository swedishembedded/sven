// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The goal of an agent step.
//!
//! An `agent` step with a goal does not end when its loop does: the goal
//! policy of interactive goals (`sven_machines::machines::goal`) decides.
//! After each goal turn (one run of the loop until the model answers without
//! calling a tool) [`after_turn`] says check, continue or stop; a check runs
//! the goal's gate step through the gate tool, inside the step, and
//! [`after_check`] decides on its verdict. Continuing is another turn in the
//! step's conversation with the policy's instruction. Stopping completes the
//! step when the goal is met, and otherwise continues at the goal's
//! `on_given_up`, which ends the task's attempt as failed with the goal's
//! reason.
//!
//! The model reports on the goal with `update_goal`, answered here and never
//! an effect. A person changes, clears or marks the goal met with an input
//! event ([`GOAL_CONTROL_SIGNAL`]), recorded as their decision.
//!
//! Swedish Embedded AB implements agents that keep working toward an
//! objective until it is verifiably done for its clients. If your team needs
//! expertise in supervising long-running agent work then you can procure our
//! services by sending an email to info@swedishembedded.com.

use serde_json::{json, Value};
use sven_harness_spec::{PlanPrimitive, PlanStep, StepGoal, GATE_TOOL};
use sven_hsm::{Context, Effect, ProposedToolCall, Reaction, ToolCallId};
use sven_machines::machines::goal::{after_check, after_turn, instruction, mark_met, Next};
use sven_machines::machines::goal_flow::parse_report;
use sven_vocab::goal::{
    bounded, Goal, GoalCheck, GoalStatus, DEFAULT_MAX_TURNS, MAX_OBJECTIVE_CHARS, UPDATE_GOAL_TOOL,
};
use sven_vocab::turn::Steering;
use sven_vocab::{GoalControl, TurnRequest};

use super::agent_loop::agent_request;
use super::command_gate::{check_outcome, gate_args, GATE_CAPABILITY, INTERRUPTED_OPERATION};
use super::HarnessMachine;
use crate::run::agent_loop::AgentLoop;
use crate::run::approval::HeldCall;
use crate::run::goal::StepGoalState;
use crate::run::{step_call_id, HarnessRunState, TraceRecord};
use crate::state::HarnessState;

pub use sven_vocab::GOAL_CONTROL_SIGNAL;

/// The origin of a goal turn's user message.
const GOAL_ORIGIN: &str = "goal";
/// Who decided, when the host did not say.
const SOMEONE: &str = "a person";

/// Records a change of the step's goal.
fn record(run: &mut HarnessRunState, change: &str, by: Option<&str>) {
    let Some(state) = run.goal.as_ref() else {
        return;
    };
    run.trace.push(TraceRecord::Goal {
        step: state.step.clone(),
        change: change.to_string(),
        goal: Box::new(state.goal.clone()),
        by: by.map(str::to_string),
    });
}

impl HarnessMachine {
    /// The goal of the agent step `step`, when it has one.
    fn step_goal(&self, step: &str) -> Option<StepGoal> {
        match &self.plan().step(step)?.primitive {
            PlanPrimitive::Agent { goal, .. } => goal.clone(),
            _ => None,
        }
    }

    /// The agent step `step` starts (or starts again after an interrupted
    /// turn): its goal is set the first time, kept otherwise. Answers the
    /// goal's instruction for the turn, to follow the step's prompt.
    pub(super) fn goal_begins(
        &mut self,
        run: &mut HarnessRunState,
        step: &PlanStep,
    ) -> Option<String> {
        let goal = self.step_goal(&step.id)?;
        if let Some(state) = run.goal.as_mut().filter(|g| g.step == step.id) {
            state.checking = None;
            state.turn = Default::default();
            return Some(instruction(&state.goal, state.goal.turns_used == 0, &[]));
        }
        let objective = match run.resolve_value(&Value::String(goal.objective.clone())) {
            Value::String(text) => text,
            other => other.to_string(),
        };
        let check = goal.check.as_deref().and_then(|id| {
            let primitive = &self.plan().step(id)?.primitive;
            let args = gate_args(run, primitive);
            let argv = args["steps"][0]["argv"]
                .as_array()?
                .iter()
                .filter_map(|a| a.as_str().map(str::to_string))
                .collect();
            Some(GoalCheck {
                argv,
                timeout_secs: args["timeout_secs"].as_u64().unwrap_or_default(),
            })
        });
        let state = StepGoalState {
            step: step.id.clone(),
            goal: Goal::new(
                format!("{}#{}", step.id, run.counts.steps),
                bounded(&objective, MAX_OBJECTIVE_CHARS),
                Some(goal.max_turns.unwrap_or(DEFAULT_MAX_TURNS)),
                check,
            ),
            turn: Default::default(),
            checking: None,
            checks: 0,
            cleared: false,
            decided: false,
            text: String::new(),
            stop: String::new(),
        };
        let opening = instruction(&state.goal, true, &[]);
        run.goal = Some(state);
        record(run, "set", None);
        Some(opening)
    }

    /// Notes what the agent's turn did for its goal and answers its goal
    /// reports, which never become effects: they leave `calls`.
    pub(super) fn goal_reports(
        run: &mut HarnessRunState,
        agent: &mut AgentLoop,
        proposed: &[ProposedToolCall],
        calls: &mut Vec<&ProposedToolCall>,
    ) {
        let Some(state) = run
            .goal
            .as_mut()
            .filter(|g| g.step == agent.step && !g.cleared)
        else {
            return;
        };
        state.turn.acted |= proposed.iter().any(|call| call.name != UPDATE_GOAL_TOOL);
        let (reports, rest): (Vec<&ProposedToolCall>, Vec<&ProposedToolCall>) = calls
            .drain(..)
            .partition(|call| call.name == UPDATE_GOAL_TOOL);
        *calls = rest;
        for call in reports {
            let answer = match parse_report(&call.args) {
                Some(report) => {
                    state.turn.report = Some(report);
                    "ok: reported; the goal's rules decide what happens next".to_string()
                }
                None => "error: give `status` \"complete\" with `evidence`, or \"blocked\" with \
                         `blocker` and the other fields"
                    .to_string(),
            };
            agent
                .answered
                .insert(call.call_id.as_uuid().to_string(), answer);
        }
    }

    /// The agent's loop ended with `text`: with a goal, its policy decides
    /// what follows; `None` when the step has no goal (or it was cleared) and
    /// ends as any agent step does.
    pub(super) fn goal_turn_ended(
        &mut self,
        run: &mut HarnessRunState,
        agent: &AgentLoop,
        stop: &str,
        text: &str,
        ctx: &mut Context,
    ) -> Option<Reaction<HarnessState>> {
        let state = run.goal.as_mut().filter(|g| g.step == agent.step)?;
        if state.cleared {
            run.goal = None;
            return None;
        }
        state.text = text.to_string();
        state.stop = stop.to_string();
        let turn = std::mem::take(&mut state.turn);
        let next = after_turn(&mut state.goal, &turn);
        Some(self.goal_next(run, agent.clone(), next, ctx))
    }

    /// The check of the goal answered, or failed: `None` when `call_id` is
    /// not the check in flight.
    pub(super) fn goal_check_settled(
        &mut self,
        run: &mut HarnessRunState,
        call_id: ToolCallId,
        report: Result<&Value, &str>,
        ctx: &mut Context,
    ) -> Option<Reaction<HarnessState>> {
        let state = run.goal.as_ref().filter(|g| g.checking == Some(call_id))?;
        let agent = run.agent.clone().filter(|a| a.step == state.step)?;
        let check = self.step_goal(&state.step)?.check?;
        if report == Err(INTERRUPTED_OPERATION) {
            // A check whose answer never arrived proved nothing: run it again.
            return Some(self.run_goal_check(run, agent, &check, ctx));
        }
        let timeout = match self.plan().step(&check).map(|s| &s.primitive) {
            Some(PlanPrimitive::Gate { timeout_secs, .. }) => *timeout_secs,
            _ => 0,
        };
        let outcome = check_outcome(report, timeout);
        run.trace.push(TraceRecord::GateEvaluated {
            step: check.clone(),
            passed: outcome.passed,
            kind: outcome.kind.to_string(),
            exit_code: outcome.exit_code,
        });
        run.store_step_value(&check, outcome.value, None);
        let state = run.goal.as_mut()?;
        state.checking = None;
        if state.cleared {
            run.goal = None;
            return Some(self.finish_agent_step(run, &agent, ctx));
        }
        let turn = state.turn.clone();
        let next = after_check(&mut state.goal, &outcome.verdict, &turn);
        record(run, "checked", None);
        Some(self.goal_next(run, agent, next, ctx))
    }

    /// Does what the policy said: check, take another turn, or stop.
    fn goal_next(
        &mut self,
        run: &mut HarnessRunState,
        agent: AgentLoop,
        next: Next,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        match next {
            Next::Check(_) => match self.step_goal(&agent.step).and_then(|g| g.check) {
                Some(check) => self.run_goal_check(run, agent, &check, ctx),
                None => self.fail_now(run, "internal", "a goal check without its gate step", ctx),
            },
            Next::Continue(text) => self.goal_turn(run, agent, text, ctx),
            Next::Stop => self.goal_stopped(run, agent, ctx),
        }
    }

    /// Starts the goal's check: its gate step's command, by the gate tool,
    /// while the step waits as it does for its own tool calls.
    fn run_goal_check(
        &mut self,
        run: &mut HarnessRunState,
        mut agent: AgentLoop,
        check: &str,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(primitive) = self.plan().step(check).map(|s| s.primitive.clone()) else {
            return self.fail_now(run, "unknown_step", "the goal's check step vanished", ctx);
        };
        run.counts.tool_calls += 1;
        if run.exceeds_tool_budget(self.run.plan()) {
            return self.fail_now(
                run,
                "tool_call_budget",
                "the run exceeded its tool-call budget",
                ctx,
            );
        }
        let Some(state) = run.goal.as_mut() else {
            return self.fail_now(run, "internal", "a goal check without a goal", ctx);
        };
        state.checks += 1;
        let call_id = step_call_id(&self.run.plan().name, &format!("{check}#{}", state.checks));
        state.checking = Some(call_id);
        let args = gate_args(run, &primitive);
        // Held for approval like any call of the step.
        agent.calls.insert(
            call_id.as_uuid().to_string(),
            HeldCall {
                name: GATE_TOOL.to_string(),
                capability: GATE_CAPABILITY,
                args: args.clone(),
            },
        );
        agent.pending.clear();
        run.agent = Some(agent);
        run.store(ctx);
        Reaction::Handled(vec![Effect::CallTool {
            call_id,
            name: GATE_TOOL.to_string(),
            capability: GATE_CAPABILITY,
            args,
        }])
    }

    /// Another goal turn, in the step's conversation, carrying what the
    /// person sent meanwhile ahead of the policy's instruction.
    fn goal_turn(
        &mut self,
        run: &mut HarnessRunState,
        agent: AgentLoop,
        text: String,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        record(run, "turn", None);
        run.counts.model_turns += 1;
        if run.exceeds_model_budget(self.run.plan()) {
            return self.fail_now(
                run,
                "model_turn_budget",
                "the run exceeded its model-turn budget",
                ctx,
            );
        }
        let steering = std::mem::take(&mut run.steering);
        let instruction = steering
            .iter()
            .map(|s| s.text.trim())
            .filter(|t| !t.is_empty())
            .chain(std::iter::once(text.as_str()))
            .collect::<Vec<_>>()
            .join("\n\n");
        let effect = agent_request(
            TurnRequest {
                thread: agent.thread.clone(),
                tools: agent.tools.clone(),
                answered_calls: Vec::new(),
                role: agent.role.clone(),
                decoding: agent.decoding,
                origin: Some(GOAL_ORIGIN.to_string()),
                attachments: steering.into_iter().flat_map(|s| s.attachments).collect(),
                instruction,
                ..TurnRequest::default()
            },
            agent.open,
        );
        run.agent = Some(agent);
        run.store(ctx);
        self.cache_effect(effect.clone());
        Reaction::Handled(vec![effect])
    }

    /// The goal stopped: a goal that is met completes the step; one the
    /// agent gave up on continues at the goal's failure, with the goal kept
    /// where that step reads its reason.
    fn goal_stopped(
        &mut self,
        run: &mut HarnessRunState,
        agent: AgentLoop,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(state) = run.goal.clone() else {
            return self.finish_agent_step(run, &agent, ctx);
        };
        if state.goal.status == GoalStatus::Completed {
            if !state.decided {
                record(run, "met", None);
            }
            return self.finish_agent_step(run, &agent, ctx);
        }
        record(run, "given_up", None);
        let Some(goal) = self.step_goal(&agent.step) else {
            return self.fail_now(run, "internal", "a goal without its plan", ctx);
        };
        if let Some(name) = &agent.stop_as {
            run.facts
                .insert(name.clone(), Value::String(state.stop.clone()));
        }
        run.facts.insert(
            goal.fact.clone(),
            serde_json::to_value(&state.goal).unwrap_or(Value::Null),
        );
        run.goal = None;
        run.agent = None;
        run.awaiting = None;
        run.inflight = None;
        self.walk_to(run, &goal.on_given_up, ctx)
    }

    /// Completes the agent step with the answer its goal turns ended with.
    fn finish_agent_step(
        &mut self,
        run: &mut HarnessRunState,
        agent: &AgentLoop,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let (stop, text) = run
            .goal
            .take()
            .map(|g| (g.stop, g.text))
            .unwrap_or_else(|| ("concluded".to_string(), String::new()));
        self.complete_agent_step(run, agent, &stop, &text, ctx)
    }

    /// A person's control of the goal of the step that runs: change it,
    /// clear it or mark it met. A control for a task whose step is not the
    /// one with a goal changes nothing.
    pub(super) fn on_goal_control(
        &mut self,
        payload: &Value,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let mut run = self.run_state(ctx);
        let Some(step) = run.goal.as_ref().map(|g| g.step.clone()) else {
            return Reaction::Ignored;
        };
        let task = self
            .plan()
            .source_map
            .get(&step)
            .and_then(|o| o.task.clone());
        let named = payload.get("task").and_then(Value::as_str);
        let control = payload
            .get("control")
            .and_then(|c| serde_json::from_value::<GoalControl>(c.clone()).ok());
        let (true, Some(control)) = (task.is_some() && task.as_deref() == named, control) else {
            return Reaction::Ignored;
        };
        let by = payload
            .get("by")
            .and_then(Value::as_str)
            .unwrap_or(SOMEONE)
            .to_string();
        let Some(state) = run.goal.as_mut().filter(|g| !g.cleared) else {
            return Reaction::Ignored;
        };
        let change = match control {
            GoalControl::Change { objective } => {
                let objective = bounded(objective.trim(), MAX_OBJECTIVE_CHARS);
                state.goal.objective.clone_from(&objective);
                state.goal.reason = Some(format!("changed by {by}"));
                run.steering.push(Steering {
                    text: format!(
                        "The person changed your goal. It is now:\n<goal>\n{objective}\n</goal>"
                    ),
                    attachments: Vec::new(),
                });
                "changed"
            }
            GoalControl::Clear => {
                state.cleared = true;
                "cleared"
            }
            GoalControl::Met => {
                mark_met(&mut state.goal, &by);
                state.decided = true;
                "met"
            }
        };
        record(&mut run, change, Some(&by));
        run.store(ctx);
        Reaction::handled()
    }
}

/// The payload of a person's control: what [`HarnessMachine::on_goal_control`]
/// reads.
#[must_use]
pub fn goal_control_payload(task: &str, control: &GoalControl, by: Option<&str>) -> Value {
    json!({ "task": task, "control": control, "by": by })
}
