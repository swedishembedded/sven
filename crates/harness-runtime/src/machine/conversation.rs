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
//! * pause and resume (PLY-6 to PLY-8).
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::{json, Value};
use sven_harness_spec::vars::{admit, var_fact, var_set_fact, VarAccess, VariableDecl};
use sven_harness_spec::{IterateSource, PlanIteration, PlanPrimitive, PlanStep, StepContext};
use sven_hsm::{Context, Effect, Event, Reaction};
use sven_machines::machines::goal::{after_turn, Next, TurnRecord};
use sven_vocab::goal::{
    bounded, BlockerReport, Goal, GoalReport, GoalStatus, DEFAULT_MAX_TURNS, STEP_BLOCKED_AFTER,
};
use sven_vocab::loop_calls::{
    AnswerStatus, Fill, LoopCall, LoopTurn, TurnEnd, Verdict, CONVERSATION_THREAD,
    VERDICT_MAX_TOKENS, VERDICT_RE_ASKS,
};
use sven_vocab::loop_plan::PromptKind;
use sven_vocab::{Resolution, TurnRequest};

use super::HarnessMachine;
use crate::decoding::resolve_decoding;
use crate::run::{BlockedStep, ConversationTurn, HarnessRunState, Inflight, TraceRecord, Waiting};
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

    /// The header of every loop prompt: where the loop is (AWR-1 is richer;
    /// the loop tool's work package adds the rest).
    fn header(&self, run: &HarnessRunState, task: Option<&str>, item: Option<&str>) -> String {
        let mut line = format!("[Loop `{}`", self.plan().name);
        if let Some(task) = task {
            line.push_str(&format!(": step `{task}`"));
        }
        if let Some(item) = item {
            let at = run
                .facts
                .get("item_index")
                .and_then(Value::as_u64)
                .map(|i| format!(", item {}", i + 1))
                .unwrap_or_default();
            line.push_str(&format!("{at}: `{item}`"));
        }
        line.push(']');
        line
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
        let Some(end) = serde_json::from_value::<TurnEnd>(payload.clone()).ok() else {
            return Reaction::Ignored;
        };
        if state != HarnessState::WaitingForModel
            || run.awaiting != Some(Waiting::Model)
            || run.conv.is_none()
        {
            return Reaction::Ignored;
        }
        let Some(mut turn) = run.conv.take() else {
            return Reaction::Ignored;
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
        let report = end.calls.iter().find_map(|call| match call {
            LoopCall::Report { verdict } => Some(verdict.clone()),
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

    // ── fields ──────────────────────────────────────────────────────────

    /// A fill turn ended: each value it found is a fill (FIL-3); a field
    /// that is still without a value blocks (FIL-4).
    fn fill_turn_ended(
        &mut self,
        run: &mut HarnessRunState,
        turn: ConversationTurn,
        step: &PlanStep,
        end: &TurnEnd,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        if let Ok(answer) = parse_answer(&end.text, &end.stop) {
            if let Some(values) = answer.get("values").and_then(Value::as_object) {
                for (name, found) in values {
                    let value = found.get("value").cloned().unwrap_or(Value::Null);
                    if value.is_null() {
                        continue;
                    }
                    let fill = Fill {
                        name: name.clone(),
                        value,
                        source: sven_vocab::loop_plan::ValueSource::Model,
                        found_at: found
                            .get("where")
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string),
                    };
                    self.apply_fill(run, &fill, &turn.step);
                }
            }
        }
        let missing: Vec<String> = turn
            .fields
            .iter()
            .filter(|name| !field_is_set(run, name))
            .cloned()
            .collect();
        if let Some(first) = missing.first() {
            let reason = format!("needs a value for {first}");
            return self.block_step(run, &turn.step, &reason, &end.text, &missing, ctx);
        }
        if turn.step == INPUTS {
            run.current = self.plan().entry.clone();
            run.store(ctx);
            return Reaction::Transition {
                target: HarnessState::Advancing,
                effects: Vec::new(),
                rationale: "the inputs have their values".into(),
            };
        }
        self.finish_conversation_step(run, &turn, step, ctx)
    }

    /// Gives a field the value the model found, if the machine's own check
    /// accepts it (FLD-3). Returns why not.
    fn apply_fill(&self, run: &mut HarnessRunState, fill: &Fill, step: &str) {
        let plan = self.plan();
        let outcome: Result<(), String> = if let Some(decl) = plan.variables.get(&fill.name) {
            if self.list_is_frozen(run, &fill.name) {
                Err(format!(
                    "`{}` is the list of a loop that has begun; add a step after the loop for \
                     more items",
                    fill.name
                ))
            } else {
                admit(decl, fill.value.clone()).map(|value| {
                    run.facts.insert(var_fact(&fill.name), value);
                    run.facts
                        .insert(var_set_fact(&fill.name), Value::Bool(true));
                })
            }
        } else if let Some(input) = plan.inputs.as_ref().and_then(|i| i.get(&fill.name)) {
            let decl = VariableDecl {
                ty: input.ty.clone(),
                schema: input.schema.clone(),
                description: input.description.clone(),
            };
            admit(&decl, fill.value.clone()).map(|value| {
                if let Some(object) = run.inputs.as_object_mut() {
                    object.insert(fill.name.clone(), value);
                } else {
                    run.inputs = json!({ fill.name.clone(): value });
                }
            })
        } else {
            Err(format!("`{}` is not a field of this plan", fill.name))
        };
        if outcome.is_ok() {
            let text = match &fill.value {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            run.trace.push(TraceRecord::Filled {
                name: fill.name.clone(),
                source: fill.source,
                found_at: fill.found_at.clone(),
                step: step.to_string(),
                preview: text.chars().take(PREVIEW_CHARS).collect(),
            });
        }
    }

    /// Whether `name` is the list of a `for_each` that has begun (FLD-10).
    fn list_is_frozen(&self, run: &HarnessRunState, name: &str) -> bool {
        self.plan().steps.values().any(|step| {
            matches!(
                &step.primitive,
                PlanPrimitive::Iterate {
                    iteration: PlanIteration::ForEach {
                        source: IterateSource::Variable(source),
                        ..
                    },
                    ..
                } if source == name && run.iterations.contains_key(&step.id)
            )
        })
    }

    /// The fill prompt that opens a run whose required input has no value
    /// (FLD-5): `Some` effect when there is one to ask.
    pub(super) fn fill_inputs_turn(
        &mut self,
        run: &mut HarnessRunState,
        ctx: &mut Context,
    ) -> Option<Reaction<HarnessState>> {
        if !self.is_conversation_driven() {
            return None;
        }
        let missing: Vec<String> = self
            .plan()
            .inputs
            .iter()
            .flatten()
            .filter(|(name, input)| {
                input.required
                    && input.default.is_none()
                    && run
                        .inputs
                        .get(name.as_str())
                        .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
            })
            .map(|(name, _)| name.clone())
            .collect();
        if missing.is_empty() {
            return None;
        }
        let described = missing
            .iter()
            .map(|name| {
                let input = &self.plan().inputs.as_ref().map(|i| i[name].clone());
                let (ty, description) = input
                    .as_ref()
                    .map(|i| {
                        (
                            serde_json::to_value(&i.ty)
                                .ok()
                                .and_then(|v| v.as_str().map(str::to_string))
                                .unwrap_or_default(),
                            i.description.clone().unwrap_or_default(),
                        )
                    })
                    .unwrap_or_default();
                format!("- `{name}` ({ty}): {description}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let body = format!(
            "These fields have no value yet:\n{described}\nFind each value in the conversation, \
             the files or the services, and call `loop` with action `fill`. If you cannot find \
             a value, say so and name the field."
        );
        let step = PlanStep {
            id: INPUTS.to_string(),
            primitive: PlanPrimitive::Return { value: Value::Null },
        };
        let turn = ConversationTurn {
            step: INPUTS.to_string(),
            kind: PromptKind::Fill,
            attempt: 1,
            turn: 0,
            policy: None,
            asks: 0,
            text: String::new(),
            acted: false,
            stop: String::new(),
            fields: missing.clone(),
        };
        let schema = self.fill_schema(&missing);
        Some(self.send_turn(
            run,
            turn,
            format!("{body}\n\nAnswer with one JSON object that fits this schema: {schema}"),
            Some((schema, "fill")),
            (sven_vocab::TurnDecoding::default(), None),
            &step,
            ctx,
        ))
    }

    /// The schema of a fill turn's answer, made from the fields it asks for
    /// (FIL-2, CON-5).
    pub(super) fn fill_schema(&self, names: &[String]) -> Value {
        let plan = self.plan();
        let value_schema = |name: &str| -> Value {
            let (ty, schema) = match plan.variables.get(name) {
                Some(decl) => (
                    serde_json::to_value(&decl.ty).unwrap_or(Value::Null),
                    decl.schema.clone(),
                ),
                None => (
                    plan.inputs
                        .as_ref()
                        .and_then(|i| i.get(name))
                        .map(|i| serde_json::to_value(&i.ty).unwrap_or(Value::Null))
                        .unwrap_or(Value::Null),
                    None,
                ),
            };
            match (ty.as_str(), schema) {
                (Some("json"), Some(schema)) => json!({ "anyOf": [schema, { "type": "null" }] }),
                (Some("json"), None) => json!({}),
                (Some("number"), _) => json!({ "type": ["number", "null"] }),
                (Some("boolean"), _) => json!({ "type": ["boolean", "null"] }),
                _ => json!({ "type": ["string", "null"] }),
            }
        };
        let properties: serde_json::Map<String, Value> = names
            .iter()
            .map(|name| {
                (
                    name.clone(),
                    json!({
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["value", "where"],
                        "properties": {
                            "value": value_schema(name),
                            "where": { "type": "string" }
                        }
                    }),
                )
            })
            .collect();
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["values", "cannot_find"],
            "properties": {
                "values": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": names,
                    "properties": properties
                },
                "cannot_find": { "type": "array", "items": { "type": "string" } }
            }
        })
    }

    // ── Blocked ─────────────────────────────────────────────────────────

    /// The step cannot go on without a person: the run rests (BLK-1).
    pub(super) fn block_step(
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
        run.trace.push(TraceRecord::Blocked {
            step: step.to_string(),
            task: task.clone(),
            reason: reason.to_string(),
        });
        run.blocked = Some(BlockedStep {
            step: step.to_string(),
            task,
            item,
            reason: reason.to_string(),
            evidence: evidence.to_string(),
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
    pub(super) fn block_at_failure(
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
    pub(super) fn conversation_turn_failed(
        &mut self,
        run: &mut HarnessRunState,
        error: &str,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let Some(turn) = run.conv.take() else {
            return self.fail_now(run, "side_effect_failed", error, ctx);
        };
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
    pub(super) fn resolve_blocked(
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
    pub(super) fn on_loop_pause(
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

    /// Rests the run at the step the walk points at.
    pub(super) fn rest_paused(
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
    fn rest_paused_in_step(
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
    pub(super) fn on_paused(&mut self, event: &Event, ctx: &mut Context) -> Reaction<HarnessState> {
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
    pub(super) fn on_blocked(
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

/// The key of a task's attempts: the task, and the item it runs for.
fn attempt_key(task: Option<&str>, item: Option<&str>) -> String {
    format!(
        "{}\u{1f}{}",
        task.unwrap_or_default(),
        item.unwrap_or_default()
    )
}

/// Whether the field `name` has a value: a variable that was set, or an input.
fn field_is_set(run: &HarnessRunState, name: &str) -> bool {
    run.facts
        .get(&var_set_fact(name))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || run
            .inputs
            .get(name)
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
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
