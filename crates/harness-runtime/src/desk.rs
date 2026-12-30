// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Where the calls of the conversation's agent to its loop are answered
//! (SL-SPEC-014 VRD-1, FIL-1).
//!
//! A `conversation` step's turns happen in the conversation's own session,
//! not in the harness run's kernel. The tool the model calls there lives in
//! that session, so it needs one place that knows the run it serves: the
//! [`LoopDesk`]. The run opens it with its plan; the tool's `report` and
//! `fill` actions ask it. The desk validates each call with the same checks
//! the machine applies again when it reads the turn's end, answers the model
//! in the same call, and keeps the accepted ones for the turn's end.
//!
//! The desk validates what the machine will validate again: its answer is
//! the model's chance to correct a call within the turn, never what decides
//! a step.
//!
//! Swedish Embedded AB implements solutions for letting an agent follow a
//! plan inside the conversation a person works in, with a check at each step,
//! for its clients. If your team needs expertise in agent workflow engines
//! then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use serde_json::Value;
use sven_harness_spec::vars::{admit, VariableDecl};
use sven_harness_spec::HarnessPlan;
use sven_vocab::loop_calls::{Fill, LoopCall, Verdict};
use sven_vocab::loop_plan::ValueSource;

/// What a plan lets the model fill: its variables and its inputs.
#[derive(Debug, Clone, Default)]
struct Fields(BTreeMap<String, VariableDecl>);

impl Fields {
    fn of(plan: &HarnessPlan) -> Self {
        let mut fields: BTreeMap<String, VariableDecl> = plan.variables.clone();
        for (name, input) in plan.inputs.iter().flatten() {
            fields.entry(name.clone()).or_insert_with(|| VariableDecl {
                ty: input.ty.clone(),
                schema: input.schema.clone(),
                description: input.description.clone(),
            });
        }
        Self(fields)
    }
}

#[derive(Debug, Default)]
struct Open {
    fields: Fields,
    /// The calls accepted in the turn in flight.
    calls: Vec<LoopCall>,
    /// A turn that a loop prompt started is in flight: a `report` is for the
    /// step it prompted for, so it is refused outside one.
    in_turn: bool,
}

/// The calls the conversation's agent makes to the loop that drives it. One
/// desk serves one conversation; a run opens it and closes it again.
#[derive(Debug, Default)]
pub struct LoopDesk {
    open: Mutex<Option<Open>>,
}

impl LoopDesk {
    /// A desk with no loop at it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A loop of `plan` drives the conversation now.
    pub fn open(&self, plan: &HarnessPlan) {
        *self.lock() = Some(Open {
            fields: Fields::of(plan),
            calls: Vec::new(),
            in_turn: false,
        });
    }

    /// The loop no longer drives the conversation: its calls are refused.
    pub fn close(&self) {
        *self.lock() = None;
    }

    /// Whether a loop drives the conversation.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.lock().is_some()
    }

    /// A turn of the loop begins: what an earlier turn left is dropped.
    pub fn begin_turn(&self) {
        if let Some(open) = self.lock().as_mut() {
            open.calls.clear();
            open.in_turn = true;
        }
    }

    /// A turn of the loop begins and ends with the returned guard: dropping
    /// it, on any exit path, ends the turn and discards what it kept, so a
    /// turn that failed or was cancelled never leaves the desk in a turn.
    #[must_use]
    pub fn turn(&self) -> TurnGuard<'_> {
        self.begin_turn();
        TurnGuard(self)
    }

    /// The turn ended: the calls it made that were accepted, in order.
    #[must_use]
    pub fn end_turn(&self) -> Vec<LoopCall> {
        self.lock()
            .as_mut()
            .map(|open| {
                open.in_turn = false;
                std::mem::take(&mut open.calls)
            })
            .unwrap_or_default()
    }

    /// The model's `report` call: a verdict, valid or not (VRD-3). The answer
    /// tells it what is wrong, and it can call again in the same turn.
    ///
    /// # Errors
    ///
    /// Why the call is not accepted.
    pub fn report(&self, args: &Value) -> Result<String, String> {
        let mut guard = self.lock();
        let open = guard.as_mut().ok_or_else(no_loop)?;
        if !open.in_turn {
            return Err(
                "a report answers a prompt of the loop, and none is open in this turn. If you just \
                 started the loop, end your turn now: its first prompt comes by itself as a turn of \
                 its own after this one, and you do and report the step then"
                    .into(),
            );
        }
        if open
            .calls
            .iter()
            .any(|call| matches!(call, LoopCall::Report { .. }))
        {
            return Err("you reported on this step already; the first valid report counts".into());
        }
        // The call has the verdict's four fields next to the call's own
        // `action`, which is not part of the verdict.
        let mut verdict = args.clone();
        if let Some(object) = verdict.as_object_mut() {
            object.remove("action");
            object.retain(|_, v| !v.is_null());
        }
        let verdict = Verdict::parse(&verdict, false)
            .map_err(|why| format!("the report is not valid: {why}"))?;
        let word = match verdict.status {
            sven_vocab::loop_calls::AnswerStatus::Blocked => "blocked",
            _ => "done",
        };
        open.calls.push(LoopCall::Report { verdict });
        Ok(format!("ok: reported {word}"))
    }

    /// Whether a turn that a loop prompt started is in flight. This says
    /// where a `fill` can be kept; it is not who is calling: authority is the
    /// machine's fact about the call's turn (SL-SPEC-014 AUT-1), never this.
    #[must_use]
    pub fn in_turn(&self) -> bool {
        self.lock().as_ref().is_some_and(|open| open.in_turn)
    }

    /// The model's `fill` call: a value for a field, checked against the
    /// field's declaration (FLD-3).
    ///
    /// # Errors
    ///
    /// Why the value is not accepted.
    pub fn fill(&self, args: &Value) -> Result<String, String> {
        let mut guard = self.lock();
        let open = guard.as_mut().ok_or_else(no_loop)?;
        if !open.in_turn {
            return Err(
                "no loop prompt is open in this turn, so the value cannot be kept for a step. If you \
                 just started the loop, end your turn now: its first prompt comes by itself as a \
                 turn of its own after this one, and you fill the value then"
                    .into(),
            );
        }
        let fill = check_fill(&open.fields, args)?;
        let name = fill.name.clone();
        open.calls.push(LoopCall::Fill { fill });
        Ok(format!("ok: `{name}` is filled"))
    }
}

/// A turn in flight at a desk; see [`LoopDesk::turn`].
#[derive(Debug)]
pub struct TurnGuard<'a>(&'a LoopDesk);

impl TurnGuard<'_> {
    /// Ends the turn and returns the calls it made that were accepted.
    #[must_use]
    pub fn finish(self) -> Vec<LoopCall> {
        self.0.end_turn()
    }
}

impl Drop for TurnGuard<'_> {
    fn drop(&mut self) {
        let _ = self.0.end_turn();
    }
}

/// The fill `args` ask for, checked against the fields of `plan`: for a plan
/// that no run has started, where the value is kept with the plan (FLD-3).
///
/// # Errors
///
/// Why the value is not accepted.
pub fn fill_for_plan(plan: &HarnessPlan, args: &Value) -> Result<Fill, String> {
    check_fill(&Fields::of(plan), args)
}

fn check_fill(fields: &Fields, args: &Value) -> Result<Fill, String> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or("give the field's `name` and its `value`")?;
    let Some(decl) = fields.0.get(name) else {
        let known: Vec<&str> = fields.0.keys().map(String::as_str).collect();
        return Err(format!(
            "`{name}` is not a field of this plan (its fields: {})",
            known.join(", ")
        ));
    };
    let value = args
        .get("value")
        .filter(|v| !v.is_null())
        .cloned()
        .ok_or_else(|| format!("give the `value` of `{name}`"))?;
    let value = admit(decl, value).map_err(|why| format!("`{name}` was not filled: {why}"))?;
    let found_at = args
        .get("found_at")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(Fill {
        name: name.to_string(),
        value,
        // The model's call is the model's word: it can never label its fill
        // as a command's or a person's, whatever `source` it sends.
        source: ValueSource::Model,
        found_at,
    })
}

fn no_loop() -> String {
    "no loop drives this conversation".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan() -> HarnessPlan {
        sven_harness_spec::compile_str(
            r#"
api_version: "2"
name: p
agent: { context: conversation }
execution: { limits: { steps: 20, model_turns: 10 } }
inputs:
  topic: { type: string }
variables:
  files: { type: json, description: "Paths, as a JSON array" }
workflow:
  - name: list
    task: List them.
    vars: { files: required }
"#,
        )
        .unwrap()
    }

    #[test]
    fn a_desk_with_no_loop_refuses_every_call() {
        let desk = LoopDesk::new();
        assert!(desk
            .report(&json!({"status": "done", "evidence": "x"}))
            .is_err());
        assert!(desk.fill(&json!({"name": "files", "value": []})).is_err());
    }

    #[test]
    fn a_valid_report_is_kept_for_the_turn_s_end_and_an_invalid_one_is_answered() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        let outside = desk
            .report(&json!({"status": "done", "evidence": "x"}))
            .unwrap_err();
        assert!(outside.contains("none is open in this turn"), "{outside}");
        desk.begin_turn();
        let why = desk
            .report(&json!({"action": "report", "status": "done", "evidence": ""}))
            .unwrap_err();
        assert!(why.contains("evidence"), "{why}");
        assert!(
            desk.end_turn().is_empty(),
            "an invalid call is kept for nothing"
        );
        desk.begin_turn();
        desk.report(
            &json!({"action": "report", "status": "done", "evidence": "all green",
                            "obstacle": null, "needs": []}),
        )
        .unwrap();
        assert!(desk
            .report(&json!({"status": "blocked", "obstacle": "x"}))
            .is_err());
        let calls = desk.end_turn();
        assert_eq!(calls.len(), 1);
        assert!(desk.end_turn().is_empty(), "taken once");
    }

    #[test]
    fn a_fill_is_checked_against_the_field_and_names_the_fields_that_exist() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        desk.begin_turn();
        let why = desk.fill(&json!({"name": "nope", "value": 1})).unwrap_err();
        assert!(why.contains("files") && why.contains("topic"), "{why}");
        assert!(desk.fill(&json!({"name": "topic", "value": 5})).is_err());
        desk.fill(&json!({"name": "files", "value": ["a.rs"], "found_at": "grep"}))
            .unwrap();
        desk.fill(&json!({"name": "topic", "value": "logging"}))
            .unwrap();
        assert_eq!(desk.end_turn().len(), 2);
    }

    /// Spec FLD-7: a value the model gives is the model's, whatever `source`
    /// it claims; and a fill outside a turn is refused, not kept for none.
    #[test]
    fn a_models_fill_is_always_the_models_and_needs_a_turn() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        let call = json!({"name": "topic", "value": "x", "source": "command"});
        assert!(desk.fill(&call).is_err(), "no turn is in flight");
        desk.begin_turn();
        desk.fill(&call).unwrap();
        let Some(LoopCall::Fill { fill }) = desk.end_turn().pop() else {
            panic!("a fill was kept");
        };
        assert_eq!(fill.source, ValueSource::Model);
        let prefill = fill_for_plan(&plan(), &call).unwrap();
        assert_eq!(prefill.source, ValueSource::Model);
    }

    /// The agent that started the loop in a person's turn and goes on to
    /// do the first step there is told to end its turn: the loop's first
    /// prompt comes by itself after it (owner's report, 2026-12-30).
    #[test]
    fn a_report_or_fill_outside_a_loop_prompt_says_to_end_the_turn() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        let report = desk
            .report(&serde_json::json!({"action": "report", "status": "done", "evidence": "x"}))
            .unwrap_err();
        let fill = desk
            .fill(&serde_json::json!({"action": "fill", "name": "x", "value": "y"}))
            .unwrap_err();
        for refusal in [report, fill] {
            assert!(refusal.contains("end your turn now"), "{refusal}");
            assert!(refusal.contains("comes by itself"), "{refusal}");
        }
    }

    #[test]
    fn the_desk_knows_whether_a_loop_prompt_started_the_turn() {
        let desk = LoopDesk::new();
        assert!(!desk.in_turn());
        desk.open(&plan());
        assert!(!desk.in_turn());
        desk.begin_turn();
        assert!(desk.in_turn());
        let _ = desk.end_turn();
        assert!(!desk.in_turn());
    }

    #[test]
    fn a_turn_guard_ends_the_turn_on_every_exit() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        {
            let _turn = desk.turn();
            assert!(desk.in_turn());
        }
        assert!(!desk.in_turn(), "dropped without finishing");
        let turn = desk.turn();
        desk.fill(&json!({"name": "topic", "value": "x"})).unwrap();
        assert_eq!(turn.finish().len(), 1);
        assert!(!desk.in_turn());
    }

    #[test]
    fn a_fill_for_a_plan_that_has_not_started_is_checked_the_same_way() {
        let plan = plan();
        let fill = fill_for_plan(&plan, &json!({"name": "files", "value": ["a"]})).unwrap();
        assert_eq!(fill.name, "files");
        assert!(fill_for_plan(&plan, &json!({"name": "topic", "value": 3})).is_err());
    }

    #[test]
    fn closing_the_desk_refuses_later_calls() {
        let desk = LoopDesk::new();
        desk.open(&plan());
        desk.close();
        assert!(!desk.is_open());
        assert!(desk.fill(&json!({"name": "files", "value": []})).is_err());
    }
}
