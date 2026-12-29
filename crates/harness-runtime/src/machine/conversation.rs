// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Message steps whose turns the conversation's agent takes (SL-SPEC-014
//! sections 8.2, 9, 10 and 32).
//!
//! The walk of the machine does not change: a `conversation` step emits one
//! `CallLlm` effect on the conversation's thread and waits, as any model turn
//! does. The host that owns the conversation answers it with the end of the
//! turn ([`LOOP_TURN_SIGNAL`]), carrying what the model said it did in it: a
//! verdict, a value for a field. Everything the model's words can change is
//! decided here, from those calls and the machine's own checks, and never from
//! the model's text (MOD-1).
//!
//! What this module decides:
//!
//! * who completes a step: a valid `report` call, else exactly one verdict
//!   turn (VRD-1), asked again at most two times (VRD-3), under the goal
//!   policy with one `blocked` report enough (DON-8, DON-9);
//! * how a field gets its value: a `fill` call, else one constrained fill turn
//!   (FIL-1, FIL-2), and a field that is still empty blocks (FIL-4);
//! * Blocked instead of failed (BLK-1), and a person's decision (UNB-1);
//! * pause and resume (PLY-6 to PLY-8);
//! * a person's stop of the running step, which rests it Blocked (UNB-3).
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::Value;
use sven_harness_spec::vars::VarAccess;
use sven_harness_spec::{PlanPrimitive, PlanStep, StepContext, TaskLine};
use sven_hsm::{Context, Effect, Reaction};
use sven_machines::machines::goal::{after_turn, Next, TurnRecord};
use sven_vocab::goal::{
    bounded, BlockerReport, Goal, GoalReport, GoalStatus, DEFAULT_MAX_TURNS, STEP_BLOCKED_AFTER,
};
use sven_vocab::loop_calls::{
    AnswerStatus, LoopCall, LoopTurn, TurnEnd, Verdict, CONVERSATION_THREAD, VERDICT_MAX_TOKENS,
    VERDICT_RE_ASKS,
};
use sven_vocab::loop_plan::PromptKind;
use sven_vocab::TurnRequest;

mod fields;
mod rest;

use self::fields::field_is_set;
use super::HarnessMachine;
use crate::decoding::resolve_decoding;
use crate::run::{ConversationTurn, HarnessRunState, TraceRecord, Waiting};
use crate::state::HarnessState;

/// The step a fill of the run's inputs is attributed to: no step has run yet.
const INPUTS: &str = "inputs";
/// The origin a loop turn's request carries.
const LOOP_ORIGIN: &str = "loop";
/// The longest text of a field's value that a trace record previews.
const PREVIEW_CHARS: usize = 400;

impl HarnessMachine {
    /// Whether this run is driven from a conversation: what cannot go on
    /// rests Blocked and a person decides (BLK-1).
    pub(super) fn is_conversation_driven(&self) -> bool {
        self.plan().context == Some(StepContext::Conversation)
    }

    // ── beginning a step ────────────────────────────────────────────────

    /// A message step with `context: conversation` begins: its prompt goes to
    /// the conversation's agent.
    pub(super) fn begin_conversation_step(
        &mut self,
        run: &mut HarnessRunState,
        step: &PlanStep,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let PlanPrimitive::Agent {
            prompt,
            origin,
            decoding,
            role,
            verdict,
            vars,
            ..
        } = &step.primitive
        else {
            return self.fail_now(
                run,
                "internal",
                "a conversation turn for a non-agent step",
                ctx,
            );
        };
        let decoding = match resolve_decoding(run, decoding) {
            Ok(d) => d,
            Err(why) => return self.fail_now(run, "invalid_setting", &why, ctx),
        };
        let kind = match origin.as_deref() {
            Some("repair") => PromptKind::Repair,
            Some("fill") => PromptKind::Fill,
            _ => PromptKind::Step,
        };
        let task = self.plan().task_of(&step.id).map(str::to_string);
        let item = self.item_of(run, task.as_deref());
        if kind == PromptKind::Step {
            if let Some(asked) =
                self.ask_for_fields_to_read(run, step, vars, task.as_deref(), item.as_deref(), ctx)
            {
                return asked;
            }
        }
        let key = attempt_key(task.as_deref(), item.as_deref());
        if origin.as_deref().unwrap_or("task") == "task" {
            *run.attempts.entry(key.clone()).or_insert(0) += 1;
        }
        let attempt = run.attempts.get(&key).copied().unwrap_or(1).max(1);
        let text = run
            .resolve_template(prompt)
            .as_str()
            .unwrap_or_default()
            .to_string();
        let mut turn = ConversationTurn {
            step: step.id.clone(),
            kind,
            attempt,
            turn: 0,
            policy: None,
            asks: 0,
            text: String::new(),
            acted: false,
            stop: String::new(),
            before_step: false,
            fields: Vec::new(),
        };
        let mut schema = None;
        let body = match kind {
            PromptKind::Fill => {
                turn.fields = vars
                    .iter()
                    .filter(|(name, access)| {
                        **access == VarAccess::Write && !field_is_set(run, name)
                    })
                    .map(|(name, _)| name.clone())
                    .collect();
                if turn.fields.is_empty() {
                    // Nothing is missing any more: the fill is not needed.
                    return self.complete_step(run, &step.id, Value::String(String::new()), ctx);
                }
                let fill = self.fill_schema(&turn.fields);
                let text =
                    format!("{text}\n\nAnswer with one JSON object that fits this schema: {fill}");
                schema = Some((fill, "fill"));
                text
            }
            PromptKind::Repair => format!(
                "{text}\n\nIf you cannot make the check pass, call `loop` with action `report`, \
                 status `blocked` and the obstacle."
            ),
            _ => {
                let mut body = text;
                if let Some(objective) = verdict {
                    let objective = run
                        .resolve_template(objective)
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    turn.policy = Some(
                        Goal::new(
                            format!("{}#{}", step.id, run.counts.steps),
                            bounded(&objective, sven_vocab::goal::MAX_OBJECTIVE_CHARS),
                            Some(self.step_max_turns()),
                            None,
                        )
                        .with_blocked_after(STEP_BLOCKED_AFTER),
                    );
                    body.push_str(&format!(
                        "\n\nDone means: {objective}\nWhen the step is done and you have checked \
                         that it really is, call `loop` with action `report`, status `done` and \
                         the evidence. If something only a person can resolve stops you, call it \
                         with status `blocked` and the obstacle."
                    ));
                }
                let writes: Vec<&String> = vars
                    .iter()
                    .filter(|(_, access)| **access == VarAccess::Write)
                    .map(|(name, _)| name)
                    .collect();
                if !writes.is_empty() {
                    body.push_str(&format!(
                        "\nFields you fill in this step, with `loop` action `fill`: {}.",
                        writes
                            .iter()
                            .map(|n| n.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                body
            }
        };
        let role = role.clone();
        self.send_turn(run, turn, body, schema, (decoding, role), step, ctx)
    }

    /// A step about to read a field that has no value asks for it first, in
    /// one constrained fill turn, once for each time the step begins (FLD-6);
    /// a field still without a value then blocks the step ("needs a value for
    /// <field>"). `None` when every field the step reads has its value.
    fn ask_for_fields_to_read(
        &mut self,
        run: &mut HarnessRunState,
        step: &PlanStep,
        vars: &std::collections::BTreeMap<String, VarAccess>,
        task: Option<&str>,
        item: Option<&str>,
        ctx: &mut Context,
    ) -> Option<Reaction<HarnessState>> {
        let missing: Vec<String> = vars
            .iter()
            .filter(|(name, access)| **access == VarAccess::Read && !field_is_set(run, name))
            .map(|(name, _)| name.clone())
            .collect();
        let asked = format!("fld6:{}:{}", step.id, item.unwrap_or(""));
        if missing.is_empty() || run.facts.contains_key(&asked) {
            return None;
        }
        run.facts.insert(asked, Value::Bool(true));
        let described = missing
            .iter()
            .map(|name| {
                let description = self
                    .plan()
                    .variables
                    .get(name)
                    .and_then(|v| v.description.clone())
                    .unwrap_or_default();
                format!("- `{name}`: {description}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let key = attempt_key(task, item);
        let turn = ConversationTurn {
            step: step.id.clone(),
            kind: PromptKind::Fill,
            attempt: run.attempts.get(&key).copied().unwrap_or(0) + 1,
            turn: 0,
            policy: None,
            asks: 0,
            text: String::new(),
            acted: false,
            stop: String::new(),
            before_step: true,
            fields: missing.clone(),
        };
        let schema = self.fill_schema(&missing);
        Some(self.send_turn(
            run,
            turn,
            format!(
                "The next step reads fields that have no value yet:\n{described}\nFind each \
                 value in the conversation, the files or the services. If you cannot find a \
                 value, say so and name the field.\n\nAnswer with one JSON object that fits \
                 this schema: {schema}"
            ),
            Some((schema, "fill")),
            (sven_vocab::TurnDecoding::default(), None),
            step,
            ctx,
        ))
    }

    /// The step's turn budget: the goal policy's default.
    fn step_max_turns(&self) -> u32 {
        DEFAULT_MAX_TURNS
    }

    /// The item of the loop the walk is in, when `task` runs inside one.
    fn item_of(&self, run: &HarnessRunState, task: Option<&str>) -> Option<String> {
        let task = task?;
        if !self.plan().loop_tasks().contains(task) {
            return None;
        }
        match run.facts.get("item_id")? {
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }

    /// Writes the loop prompt of `turn` and parks the run on it.
    #[allow(clippy::too_many_arguments)]
    fn send_turn(
        &mut self,
        run: &mut HarnessRunState,
        mut turn: ConversationTurn,
        body: String,
        schema: Option<(Value, &str)>,
        (mut decoding, role): (sven_vocab::TurnDecoding, Option<String>),
        step: &PlanStep,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        run.counts.model_turns += 1;
        if run.exceeds_model_budget(self.plan()) {
            return self.fail_now(
                run,
                "model_turn_budget",
                "the run exceeded its model-turn budget",
                ctx,
            );
        }
        turn.turn += 1;
        let task = self.plan().task_of(&step.id).map(str::to_string);
        let item = self.item_of(run, task.as_deref());
        let text = format!(
            "{}\n\n{body}",
            self.header(run, task.as_deref(), item.as_deref())
        );
        let (schema_value, schema_name) = match &schema {
            Some((value, name)) => (value.clone(), (*name).to_string()),
            None => (Value::Null, String::new()),
        };
        if schema.is_some() {
            decoding.max_output_tokens = Some(VERDICT_MAX_TOKENS);
        }
        let request = TurnRequest {
            thread: CONVERSATION_THREAD.to_string(),
            instruction: text,
            origin: Some(LOOP_ORIGIN.to_string()),
            role,
            decoding,
            schema: schema_value,
            schema_name,
            loop_turn: Some(LoopTurn {
                step: task.unwrap_or_else(|| step.id.clone()),
                item,
                attempt: turn.attempt,
                turn: turn.turn,
                prompt: turn.kind,
            }),
            ..TurnRequest::default()
        };
        let effect = Effect::CallLlm {
            request: request.to_value(),
        };
        self.cache_effect(effect.clone());
        self.park(run, step, Waiting::Model);
        run.conv = Some(turn);
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::WaitingForModel,
            effects: vec![effect],
            rationale: format!("conversation step `{}` prompts the agent", step.id),
        }
    }

    /// The header of every loop prompt (AWR-1), at most 12 lines: the loop's
    /// name, "step n of m", the step's title, for an item "item k of j" and
    /// its id, the `done` text, and the titles of the step before and the two
    /// after. It is part of the prompt entry, so it is in the record once.
    fn header(&self, run: &HarnessRunState, task: Option<&str>, item: Option<&str>) -> String {
        let plan = self.plan();
        let lines = &plan.task_lines;
        let own = task.and_then(|t| lines.iter().find(|l| l.name == t));
        let top: Vec<&TaskLine> = lines.iter().filter(|l| l.parent.is_none()).collect();
        let at = own.and_then(|own| {
            let owner = own.parent.as_deref().unwrap_or(&own.name);
            top.iter().position(|l| l.name == owner)
        });
        let mut head = format!("[Loop `{}`]", plan.name);
        if let Some(at) = at {
            head.push_str(&format!(" step {} of {}", at + 1, top.len()));
            head.push_str(&format!(": {}", top[at].title));
        } else if let Some(task) = task {
            head.push_str(&format!(" step `{task}`"));
        }
        let mut out = vec![head];
        if let (Some(item), Some(index)) =
            (item, run.facts.get("item_index").and_then(Value::as_u64))
        {
            let total = run
                .iterations
                .values()
                .find(|state| state.active.is_some())
                .map(|state| state.items.len());
            out.push(match total {
                Some(total) => format!("item {} of {total}: `{item}`", index + 1),
                None => format!("item {}: `{item}`", index + 1),
            });
        }
        if let Some(own) = own.filter(|own| own.parent.is_some()) {
            out.push(format!("part: {}", own.title));
        }
        if let Some(done) = own.and_then(|own| own.done.as_deref()) {
            out.push(format!("done: {}", done.trim().replace('\n', " ")));
        }
        if let Some(at) = at {
            if at > 0 {
                out.push(format!("before: {}", top[at - 1].title));
            }
            let next: Vec<&str> = top
                .iter()
                .skip(at + 1)
                .take(2)
                .map(|l| l.title.as_str())
                .collect();
            if !next.is_empty() {
                out.push(format!("next: {}", next.join("; ")));
            }
        }
        out.truncate(12);
        out.join("\n")
    }

    // ── the end of a turn ───────────────────────────────────────────────

    /// The host says how the turn that the machine's prompt started ended.
    pub(super) fn on_loop_turn_ended(
        &mut self,
        payload: &Value,
        state: HarnessState,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let mut run = self.run_state(ctx);
        if state != HarnessState::WaitingForModel
            || run.awaiting != Some(Waiting::Model)
            || run.conv.is_none()
        {
            return Reaction::Ignored;
        }
        let Some(mut turn) = run.conv.take() else {
            return Reaction::Ignored;
        };
        // A report of the turn's end that cannot be read blocks the step with
        // the reason: the turn happened, and ignoring its end would leave the
        // run waiting for it for good.
        let end = match serde_json::from_value::<TurnEnd>(payload.clone()) {
            Ok(end) => end,
            Err(why) => {
                run.awaiting = None;
                run.inflight = None;
                let reason = format!("the end of the turn could not be read: {why}");
                let step = turn.step.clone();
                return self.block_step(&mut run, &step, &reason, &reason, &[], ctx);
            }
        };
        let Some(step) = self.plan().step(&turn.step).cloned().or_else(|| {
            (turn.step == INPUTS).then(|| PlanStep {
                id: INPUTS.to_string(),
                primitive: PlanPrimitive::Return { value: Value::Null },
            })
        }) else {
            return self.fail_now(
                &mut run,
                "unknown_step",
                "a turn of a step that vanished",
                ctx,
            );
        };
        run.awaiting = None;
        run.inflight = None;
        for call in &end.calls {
            if let LoopCall::Fill { fill } = call {
                self.apply_fill(&mut run, fill, &turn.step);
            }
        }
        if run.stopping {
            let step = turn.step.clone();
            return self.block_stopped(&mut run, &step, &end.text, ctx);
        }
        turn.acted |= end.acted;
        match turn.kind {
            PromptKind::Confirm => self.verdict_turn_ended(&mut run, turn, &step, &end, ctx),
            PromptKind::Fill => self.fill_turn_ended(&mut run, turn, &step, &end, ctx),
            _ => {
                turn.text.clone_from(&end.text);
                turn.stop.clone_from(&end.stop);
                self.working_turn_ended(&mut run, turn, &step, &end, ctx)
            }
        }
    }

    /// A working turn (the step's prompt, a repair, a continuation or a
    /// resume) ended.
    fn working_turn_ended(
        &mut self,
        run: &mut HarnessRunState,
        turn: ConversationTurn,
        step: &PlanStep,
        end: &TurnEnd,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        // The desk checked each report when the model made it; the machine
        // checks it again, as it reads the turn's end (VRD-3): a report that
        // is not a valid verdict is no report.
        let report = end.calls.iter().find_map(|call| match call {
            LoopCall::Report { verdict } => serde_json::to_value(verdict)
                .ok()
                .and_then(|value| Verdict::parse(&value, false).ok()),
            LoopCall::Fill { .. } => None,
        });
        if turn.policy.is_none() {
            // A step with checks, a repair or a follow-up: its checks decide
            // (DON-5), and only a `blocked` report stops it at once (DON-10a).
            return match report {
                Some(verdict) if verdict.status == AnswerStatus::Blocked => {
                    self.record_verdict(run, &turn, &verdict, "call");
                    self.block_for_verdict(run, &turn.step, &verdict, ctx)
                }
                Some(verdict) => {
                    self.record_verdict(run, &turn, &verdict, "call");
                    self.finish_conversation_step(run, &turn, step, ctx)
                }
                None => self.finish_conversation_step(run, &turn, step, ctx),
            };
        }
        match report {
            Some(verdict) => {
                self.record_verdict(run, &turn, &verdict, "call");
                self.settle_verdict(run, turn, step, &verdict, ctx)
            }
            None if run.pausing => self.rest_paused_in_step(run, turn, ctx),
            None => {
                // The working turn ended without a valid call: exactly one
                // verdict turn (DON-10).
                let mut turn = turn;
                turn.kind = PromptKind::Confirm;
                turn.asks = 0;
                let body = self.confirm_text(run, step, &turn, None);
                let decoding = self.step_decoding(run, step);
                self.send_turn(
                    run,
                    turn,
                    body,
                    Some((Verdict::schema(), "verdict")),
                    decoding,
                    step,
                    ctx,
                )
            }
        }
    }

    /// The verdict turn ended: its answer is a verdict only when sven's own
    /// check says so (VRD-3).
    fn verdict_turn_ended(
        &mut self,
        run: &mut HarnessRunState,
        mut turn: ConversationTurn,
        step: &PlanStep,
        end: &TurnEnd,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let answer = parse_answer(&end.text, &end.stop);
        match answer.and_then(|value| Verdict::parse(&value, true)) {
            Ok(verdict) => {
                self.record_verdict(run, &turn, &verdict, "turn");
                self.settle_verdict(run, turn, step, &verdict, ctx)
            }
            Err(why) => {
                turn.asks += 1;
                if turn.asks > VERDICT_RE_ASKS {
                    let evidence = end.text.clone();
                    return self.block_step(
                        run,
                        &turn.step,
                        "the model gave no valid verdict",
                        &evidence,
                        &[],
                        ctx,
                    );
                }
                if run.pausing {
                    return self.rest_paused_in_step(run, turn, ctx);
                }
                let body = self.confirm_text(run, step, &turn, Some(&why));
                let decoding = self.step_decoding(run, step);
                self.send_turn(
                    run,
                    turn,
                    body,
                    Some((Verdict::schema(), "verdict")),
                    decoding,
                    step,
                    ctx,
                )
            }
        }
    }

    /// The text of the verdict turn: the question, what done means, and the
    /// schema (for a model that no provider holds to it).
    fn confirm_text(
        &self,
        run: &HarnessRunState,
        step: &PlanStep,
        turn: &ConversationTurn,
        invalid: Option<&str>,
    ) -> String {
        let task = self.plan().task_of(&step.id).unwrap_or(&step.id);
        let objective = turn
            .policy
            .as_ref()
            .map(|g| g.objective.clone())
            .unwrap_or_default();
        let _ = run;
        let mut text = String::new();
        if let Some(why) = invalid {
            text.push_str(&format!(
                "Your last answer was not a valid verdict: {why}.\n\n"
            ));
        }
        text.push_str(&format!(
            "Is step `{task}` really done? Done means: {objective}\nAnswer with one JSON object \
             and nothing else, that fits this schema: {}\n`status` is `done` when it is \
             really done (with the `evidence`), `blocked` when only a person can go on (with \
             the `obstacle`), `continue` when you have more to do. `needs` names the fields you \
             could not find.",
            Verdict::schema()
        ));
        text
    }

    fn step_decoding(
        &self,
        run: &HarnessRunState,
        step: &PlanStep,
    ) -> (sven_vocab::TurnDecoding, Option<String>) {
        match &step.primitive {
            PlanPrimitive::Agent { decoding, role, .. } => (
                resolve_decoding(run, decoding).unwrap_or_default(),
                role.clone(),
            ),
            _ => (sven_vocab::TurnDecoding::default(), None),
        }
    }

    /// A valid verdict was taken: the goal policy decides what follows.
    fn settle_verdict(
        &mut self,
        run: &mut HarnessRunState,
        mut turn: ConversationTurn,
        step: &PlanStep,
        verdict: &Verdict,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        // VRD-7: `blocked` with `needs` blocks for the field.
        if verdict.status == AnswerStatus::Blocked && !verdict.needs.is_empty() {
            return self.block_for_verdict(run, &turn.step, verdict, ctx);
        }
        let Some(mut policy) = turn.policy.take() else {
            return self.finish_conversation_step(run, &turn, step, ctx);
        };
        let record = TurnRecord {
            acted: turn.acted,
            report: match verdict.status {
                AnswerStatus::Done => Some(GoalReport::Complete {
                    evidence: verdict.evidence.clone(),
                }),
                AnswerStatus::Blocked => Some(GoalReport::Blocked(BlockerReport {
                    blocker: verdict.obstacle.clone(),
                    evidence: verdict.evidence.clone(),
                    ..BlockerReport::default()
                })),
                AnswerStatus::Continue => None,
            },
        };
        match after_turn(&mut policy, &record) {
            Next::Stop => match policy.status {
                GoalStatus::Completed => self.finish_conversation_step(run, &turn, step, ctx),
                GoalStatus::Blocked if verdict.status == AnswerStatus::Blocked => {
                    self.block_for_verdict(run, &turn.step, verdict, ctx)
                }
                _ => {
                    let reason = policy
                        .reason
                        .clone()
                        .unwrap_or_else(|| "the step cannot go on".to_string());
                    let evidence = turn.text.clone();
                    self.block_step(run, &turn.step, &reason, &evidence, &[], ctx)
                }
            },
            Next::Check(_) => self.block_step(
                run,
                &turn.step,
                "the step's policy asked for a check it does not have",
                "",
                &[],
                ctx,
            ),
            Next::Continue(_) => {
                let idle = policy.idle_turns;
                turn.policy = Some(policy);
                turn.kind = PromptKind::Continue;
                turn.asks = 0;
                turn.acted = false;
                if run.pausing {
                    return self.rest_paused_in_step(run, turn, ctx);
                }
                let mut body = "Continue with this step.".to_string();
                if idle > 0 {
                    body.push_str(&format!(
                        " Your last turn took no action ({idle} of {}). Act on the step, or \
                         report what blocks you.",
                        sven_vocab::goal::IDLE_AFTER
                    ));
                }
                let decoding = self.step_decoding(run, step);
                self.send_turn(run, turn, body, None, decoding, step, ctx)
            }
        }
    }

    /// The step is done: it stores its answer and the walk goes on.
    fn finish_conversation_step(
        &mut self,
        run: &mut HarnessRunState,
        turn: &ConversationTurn,
        step: &PlanStep,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        if let PlanPrimitive::Agent {
            stop_as: Some(name),
            ..
        } = &step.primitive
        {
            let stop = if turn.stop.is_empty() {
                "concluded"
            } else {
                &turn.stop
            };
            run.facts
                .insert(name.clone(), Value::String(stop.to_string()));
        }
        run.conv = None;
        self.complete_step(run, &step.id, Value::String(turn.text.clone()), ctx)
    }

    fn record_verdict(
        &self,
        run: &mut HarnessRunState,
        turn: &ConversationTurn,
        verdict: &Verdict,
        form: &str,
    ) {
        let task = self
            .plan()
            .task_of(&turn.step)
            .unwrap_or(&turn.step)
            .to_string();
        let item = self.item_of(run, Some(&task));
        run.trace.push(TraceRecord::Verdict {
            step: task,
            item,
            attempt: turn.attempt,
            form: form.to_string(),
            verdict: verdict.clone(),
        });
    }

    fn block_for_verdict(
        &mut self,
        run: &mut HarnessRunState,
        step: &str,
        verdict: &Verdict,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let reason = match verdict.needs.first() {
            Some(field) => format!("needs a value for {field}"),
            None => verdict.obstacle.clone(),
        };
        self.block_step(run, step, &reason, &verdict.evidence, &verdict.needs, ctx)
    }
}

/// The key of a task's attempts: the task, and the item it runs for.
fn attempt_key(task: Option<&str>, item: Option<&str>) -> String {
    format!(
        "{}\u{1f}{}",
        task.unwrap_or_default(),
        item.unwrap_or_default()
    )
}

/// The JSON of a constrained answer: bare, or in one code fence. A cut answer
/// never parses, so it is never a verdict (VRD-4).
fn parse_answer(text: &str, stop: &str) -> Result<Value, String> {
    if stop == "output_truncated" {
        return Err("the answer was cut off at its limit".into());
    }
    let text = text.trim();
    let body = text
        .strip_prefix("```")
        .and_then(|t| t.strip_suffix("```"))
        .and_then(|t| t.split_once('\n'))
        .map_or(text, |(_, body)| body.trim());
    serde_json::from_str(body).map_err(|e| format!("it is not JSON ({e})"))
}
