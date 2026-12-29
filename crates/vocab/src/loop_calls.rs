// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans for agent work in which the model's
// word is checked before it counts, for its clients. If your team needs
// expertise in verifiable agent verdicts then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What passes between a loop's machine and the conversation's agent: the
//! turn the machine asks for, what the model said it did in that turn
//! (a verdict, a value for a field), and the one rule that decides whether a
//! verdict counts (SL-SPEC-014 section 32.4).
//!
//! The machine never trusts an answer: [`Verdict::parse`] is the only way a
//! model's words become a verdict, whether they arrived as the arguments of a
//! `report` call or as the constrained answer of the verdict turn (VRD-3).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use crate::loop_plan::LoopTurn;
use crate::loop_plan::ValueSource;

/// The thread a message step with `context: conversation` takes its turns
/// in: not a thread of the harness run's own, but the conversation's.
pub const CONVERSATION_THREAD: &str = "conversation";

/// The internal signal that carries what the conversation's agent did in the
/// turn a loop prompt started (payload: [`TurnEnd`]).
pub const LOOP_TURN_SIGNAL: &str = "harness.loop.turn";

/// The internal signal that asks a run to rest at its next boundary, after
/// the turn in flight has ended (PLY-6).
pub const LOOP_PAUSE_SIGNAL: &str = "harness.loop.pause";

/// The internal signal that lets a paused run go on (PLY-8).
pub const LOOP_RESUME_SIGNAL: &str = "harness.loop.resume";

/// The internal signal of a person's "Stop here" (UNB-3): the step whose turn
/// is in flight rests Blocked when that turn ends. The host ends the turn;
/// the machine decides what the end means. Not a pause: the loop does not go
/// on until the person decides.
pub const LOOP_STOP_SIGNAL: &str = "harness.loop.stop";

/// Why a step that a person stopped is Blocked (UNB-3).
pub const STOPPED_BY_YOU: &str = "stopped by you";

/// The most characters of one string of a verdict (the bound of a goal
/// report's field).
pub const MAX_VERDICT_CHARS: usize = 2_000;

/// The most tokens a verdict turn's answer may take (VRD-4).
pub const VERDICT_MAX_TOKENS: u32 = 600;

/// How many answers that are not a valid verdict the machine asks again for
/// after the verdict turn's first one (VRD-3).
pub const VERDICT_RE_ASKS: u32 = 2;

/// The one rule of "the person goes first" (SL-SPEC-014 STR-2): a loop prompt
/// is sent only while no message of the person waits for the conversation, on
/// the host or in a queue of a service. Every place that sends a loop prompt
/// asks this.
#[must_use]
pub fn prompt_is_due(person_waits: bool) -> bool {
    !person_waits
}

/// The loop prompt that asks for the turn `request` describes, as a host
/// notice of the run `run`, with `instruction` as its text (the request's own,
/// or with [`PERSON_WROTE`] before it). A request that asks a constrained
/// answer carries its schema.
///
/// # Errors
///
/// The reason the notice is out of bounds, or the request names no step.
pub fn loop_prompt_notice(
    request: &crate::TurnRequest,
    run: &str,
    instruction: String,
) -> Result<crate::Notice, String> {
    let turn = request
        .loop_turn
        .clone()
        .ok_or("a conversation turn names no step")?;
    let origin = crate::loop_plan::MessageOrigin::Loop {
        run: run.to_string(),
        step: turn.step,
        item: turn.item,
        attempt: turn.attempt,
        turn: turn.turn,
        prompt: turn.prompt,
    };
    let notice = crate::Notice::loop_prompt(instruction, origin).map_err(|e| e.to_string())?;
    Ok(if request.schema.is_null() {
        notice
    } else {
        notice.asking(&request.schema_name, request.schema.clone())
    })
}

/// The argument the machine stamps on every call of the `loop` tool with the
/// origin of the turn that proposed it (`person`, `notice` or `loop`), over
/// whatever the model sent. The tool reads who is calling from this and from
/// nothing else; a call that lacks it is treated as not the person's.
pub const TURN_ORIGIN_ARG: &str = "_turn_origin";

/// The line a loop prompt opens with when the person wrote to the agent since
/// the loop's last prompt (STR-3).
pub const PERSON_WROTE: &str = "The person wrote to you since the last step prompt.";

/// What the model said about a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerStatus {
    /// The step is really done.
    Done,
    /// The step cannot go on without a person.
    Blocked,
    /// The model has more to do (the verdict turn only).
    Continue,
}

/// A step's verdict: the same four fields in both of its forms (VRD-2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub status: AnswerStatus,
    /// What shows that the step is done.
    #[serde(default)]
    pub evidence: String,
    /// What a person must do, when blocked.
    #[serde(default)]
    pub obstacle: String,
    /// The fields without a value that the model could not find.
    #[serde(default)]
    pub needs: Vec<String>,
}

impl Verdict {
    /// The schema of the verdict turn's answer (VRD-2), in the strict
    /// subset (CON-5).
    #[must_use]
    pub fn schema() -> Value {
        json!({
            "type": "object",
            "additionalProperties": false,
            "required": ["status", "evidence", "obstacle", "needs"],
            "properties": {
                "status": { "type": "string", "enum": ["done", "blocked", "continue"] },
                "evidence": { "type": "string" },
                "obstacle": { "type": "string" },
                "needs": { "type": "array", "items": { "type": "string" } }
            }
        })
    }

    /// Reads `value` as a verdict, or says what is wrong with it (VRD-3).
    ///
    /// `continue` is a status of the verdict turn only: a `report` call has
    /// `done` and `blocked` (DON-7), so it passes `allow_continue = false`.
    ///
    /// # Errors
    ///
    /// The reason it is not a valid verdict, in words the model can act on.
    pub fn parse(value: &Value, allow_continue: bool) -> Result<Self, String> {
        let Some(object) = value.as_object() else {
            return Err("give a JSON object with status, evidence, obstacle and needs".into());
        };
        if let Some(extra) = object
            .keys()
            .find(|k| !["status", "evidence", "obstacle", "needs"].contains(&k.as_str()))
        {
            return Err(format!("`{extra}` is not a field of a verdict"));
        }
        let text = |key: &str| -> Result<String, String> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(s)) if s.chars().count() <= MAX_VERDICT_CHARS => Ok(s.clone()),
                Some(Value::String(_)) => Err(format!(
                    "`{key}` is longer than {MAX_VERDICT_CHARS} characters"
                )),
                Some(_) => Err(format!("`{key}` is a string")),
            }
        };
        let status = match object.get("status").and_then(Value::as_str) {
            Some("done") => AnswerStatus::Done,
            Some("blocked") => AnswerStatus::Blocked,
            Some("continue") if allow_continue => AnswerStatus::Continue,
            Some(other) => {
                let allowed = if allow_continue {
                    "done, blocked or continue"
                } else {
                    "done or blocked"
                };
                return Err(format!("`status` is `{other}`; it is {allowed}"));
            }
            None => return Err("`status` is required".into()),
        };
        let (evidence, obstacle) = (text("evidence")?, text("obstacle")?);
        let needs = match object.get("needs") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|n| {
                    n.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| "`needs` lists field names".to_string())
                })
                .collect::<Result<_, _>>()?,
            Some(_) => return Err("`needs` is a list of field names".into()),
        };
        match status {
            AnswerStatus::Done if evidence.trim().is_empty() => {
                return Err("`done` needs `evidence`: what shows that the step is done".into())
            }
            AnswerStatus::Done if !needs.is_empty() => {
                return Err(
                    "`done` with `needs` is not valid: a step is not done while a field it must \
                     set has no value"
                        .into(),
                )
            }
            AnswerStatus::Blocked if obstacle.trim().is_empty() => {
                return Err("`blocked` needs `obstacle`: what a person must do".into())
            }
            _ => {}
        }
        Ok(Self {
            status,
            evidence,
            obstacle,
            needs,
        })
    }
}

/// A value the model gave a field with a `fill` call.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fill {
    pub name: String,
    pub value: Value,
    pub source: ValueSource,
    /// The model's one line of where it found the value (FLD-13).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_at: Option<String>,
}

/// A call of the loop that the model made in a turn, and sven accepted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum LoopCall {
    /// A valid `report` (VRD-1, first row).
    Report { verdict: Verdict },
    /// A `fill` that the machine's own check accepted (FIL-1).
    Fill { fill: Fill },
}

/// How a turn that a loop prompt started ended, as the host tells the
/// machine (payload of [`LOOP_TURN_SIGNAL`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnEnd {
    /// The model's last answer.
    #[serde(default)]
    pub text: String,
    /// How the turn stopped (`concluded`, `output_truncated`, ...).
    #[serde(default)]
    pub stop: String,
    /// The model called a tool other than the loop's own.
    #[serde(default)]
    pub acted: bool,
    /// The loop calls it made, accepted ones only, in order.
    #[serde(default)]
    pub calls: Vec<LoopCall>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(v: Value, allow_continue: bool) -> Result<Verdict, String> {
        Verdict::parse(&v, allow_continue)
    }

    #[test]
    fn a_done_verdict_needs_its_evidence_and_no_missing_field() {
        let ok = verdict(
            json!({"status": "done", "evidence": "all 14 call sites use it", "obstacle": "",
                   "needs": []}),
            false,
        )
        .unwrap();
        assert_eq!(ok.status, AnswerStatus::Done);
        for bad in [
            json!({"status": "done", "evidence": "  ", "obstacle": "", "needs": []}),
            json!({"status": "done", "evidence": "x", "obstacle": "", "needs": ["files"]}),
        ] {
            assert!(verdict(bad, false).is_err());
        }
    }

    #[test]
    fn a_blocked_verdict_needs_its_obstacle() {
        assert!(verdict(
            json!({"status": "blocked", "evidence": "", "obstacle": "", "needs": []}),
            false
        )
        .is_err());
        let ok = verdict(
            json!({"status": "blocked", "obstacle": "no credentials", "needs": ["token"]}),
            false,
        )
        .unwrap();
        assert_eq!(ok.needs, ["token"]);
    }

    #[test]
    fn continue_is_the_verdict_turn_s_alone() {
        let more = json!({"status": "continue", "evidence": "", "obstacle": "", "needs": []});
        assert!(verdict(more.clone(), false).is_err());
        assert_eq!(verdict(more, true).unwrap().status, AnswerStatus::Continue);
    }

    #[test]
    fn what_is_not_an_object_of_the_four_fields_is_not_a_verdict() {
        for bad in [
            json!("done"),
            json!({"status": "complete", "evidence": "x"}),
            json!({"status": "done", "evidence": "x", "extra": 1}),
            json!({"status": "done", "evidence": 7}),
            json!({"status": "done", "evidence": "x".repeat(MAX_VERDICT_CHARS + 1)}),
        ] {
            assert!(verdict(bad.clone(), true).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_verdict_schema_is_in_the_strict_subset() {
        let schema = Verdict::schema();
        assert_eq!(schema["additionalProperties"], false);
        let required: Vec<&str> = schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        for key in schema["properties"].as_object().unwrap().keys() {
            assert!(required.contains(&key.as_str()), "{key}");
        }
    }
}
