// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How a conversation step's fields get their values: the fill turn, a
//! `fill` call the machine reads again, and the run's required inputs
//! (SL-SPEC-014 FLD-3 to FLD-6, FIL-1 to FIL-4).
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use serde_json::{json, Value};
use sven_harness_spec::vars::{admit, var_fact, var_set_fact, VariableDecl};
use sven_harness_spec::{IterateSource, PlanIteration, PlanPrimitive, PlanStep};
use sven_hsm::{Context, Reaction};
use sven_vocab::loop_calls::{Fill, TurnEnd};
use sven_vocab::loop_plan::PromptKind;

use super::{parse_answer, ConversationTurn, INPUTS, PREVIEW_CHARS};
use crate::machine::HarnessMachine;
use crate::run::{HarnessRunState, TraceRecord};
use crate::state::HarnessState;

impl HarnessMachine {
    // ── fields ──────────────────────────────────────────────────────────

    /// A fill turn ended: each value it found is a fill (FIL-3); a field
    /// that is still without a value blocks (FIL-4).
    pub(super) fn fill_turn_ended(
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
        if turn.before_step {
            // The fields have their values: the step begins.
            return self.begin_conversation_step(run, step, ctx);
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
    pub(super) fn apply_fill(&self, run: &mut HarnessRunState, fill: &Fill, step: &str) {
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
    pub(in crate::machine) fn fill_inputs_turn(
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
            before_step: false,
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
    pub(in crate::machine) fn fill_schema(&self, names: &[String]) -> Value {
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
}

/// Whether the field `name` has a value: a variable that was set, or an input.
pub(super) fn field_is_set(run: &HarnessRunState, name: &str) -> bool {
    run.facts
        .get(&var_set_fact(name))
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || run
            .inputs
            .get(name)
            .is_some_and(|v| !v.is_null() && v.as_str() != Some(""))
}
