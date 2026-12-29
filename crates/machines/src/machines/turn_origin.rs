// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents whose authority comes only from the
// person they work for. If your team needs expertise in agent permission and
// provenance design then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Who started the running turn, and the tools only a person's turn may use.
//!
//! A turn starts from the person's message or from a host notice (a schedule
//! firing, a case, another session's message). A notice is never the person
//! speaking, so a turn it started may use the session's tools under their
//! usual approval rules but not the setters that change what the session
//! itself does (its standing goal, its sub-agent policy). Such a call is refused when the model
//! proposes it, never run, and the model's next request answers it with the
//! reason: the guarantee does not depend on the tool, the prompt or the
//! model.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sven_hsm::{Context, Effect};
use sven_vocab::goal::SET_GOAL_TOOL;
use sven_vocab::subagents::SET_SUBAGENT_POLICY_TOOL;

use super::loop_core::LoopState;

const ORIGIN_FACT: &str = "turn.origin";

/// Tools a turn may run only when the person started it.
pub const PERSON_ONLY_TOOLS: &[&str] = &[SET_GOAL_TOOL, SET_SUBAGENT_POLICY_TOOL];

/// The tool that reads, edits, fills and controls the conversation's loop.
pub const LOOP_TOOL: &str = "loop";

/// What a refused call is answered with in a turn that a loop prompt started.
pub const LOOP_REFUSAL: &str = "not applied: this turn was started by the loop's own prompt, \
                                which carries no authority of the person; only the person can \
                                do this, so report what you need and the person decides";

/// What a call of the `loop` tool may do in a turn the person did not start
/// (a loop prompt's, a notice's): an allowlist, so an action added later is
/// the person's until it is listed here (SL-SPEC-014 11.4, AUT-1, AUT-2).
/// `edit` is allowed because the tool itself still refuses protected steps;
/// `control` is allowed only as `pause` ([`LOOP_CONTROL_OWN`]).
const LOOP_ACTIONS_OPEN_TO_THE_MODEL: &[&str] = &["find", "read", "fill", "report", "edit"];
/// What `control` may be asked to do by the model itself: stop itself.
const LOOP_CONTROL_OWN: &[&str] = &["pause"];

/// What `update_goal` is answered with in a turn that a loop prompt started:
/// the loop drives the thread, and its verdict is the `report` call
/// (SL-SPEC-014 DON-8).
pub const LOOP_GOAL_REFUSAL: &str = "not applied: a loop drives this conversation, so there is no \
                                     goal report; call `loop` with action `report`, status \
                                     `done` or `blocked`";

/// What a refused person-only call is answered with.
pub const REFUSAL: &str = "not applied: only the person can change this, and this turn was \
                           started by a notice, not by the person";

/// Who started a turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOrigin {
    /// The person's own message. Also what a session that never recorded an
    /// origin reads as, so a conversation saved before origins existed keeps
    /// working as it did.
    #[default]
    Person,
    /// A host notice asked for the answer.
    Notice,
    /// A prompt of the loop that drives the conversation started it. The
    /// turn has no authority of the person: it is refused what a notice's
    /// turn is, and the loop calls only a person may cause (SL-SPEC-014
    /// AUT-1).
    Loop,
}

/// Records who started the turn that is starting.
pub fn begin(ctx: &mut Context, origin: TurnOrigin) {
    ctx.set_fact(ORIGIN_FACT, json!(origin));
}

/// Who started the running (or the last) turn.
#[must_use]
pub fn current(ctx: &Context) -> TurnOrigin {
    ctx.fact(ORIGIN_FACT)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// Why a call proposed in a turn of `origin` is not applied, or `None` when
/// the turn may make it. The one place that decides, so the guarantee does
/// not depend on a tool, a prompt or the model (SL-SPEC-014 AUT-2).
#[must_use]
pub fn refusal(origin: TurnOrigin, tool: &str, args: &serde_json::Value) -> Option<&'static str> {
    match origin {
        TurnOrigin::Person => None,
        TurnOrigin::Notice => {
            let person_only = PERSON_ONLY_TOOLS.contains(&tool)
                || (tool == LOOP_TOOL && loop_call_is_the_persons(args));
            let why = if tool == LOOP_TOOL {
                LOOP_REFUSAL
            } else {
                REFUSAL
            };
            person_only.then_some(why)
        }
        TurnOrigin::Loop if tool == sven_vocab::goal::UPDATE_GOAL_TOOL => Some(LOOP_GOAL_REFUSAL),
        TurnOrigin::Loop => {
            let person_only = PERSON_ONLY_TOOLS.contains(&tool)
                || (tool == LOOP_TOOL && loop_call_is_the_persons(args));
            person_only.then_some(LOOP_REFUSAL)
        }
    }
}

/// Whether a call of the `loop` tool is one only a person may cause: anything
/// the allowlist does not name, after trimming and lowercasing. Fail closed.
fn loop_call_is_the_persons(args: &serde_json::Value) -> bool {
    let word = |key: &str| {
        args.get(key)
            .and_then(serde_json::Value::as_str)
            .map(|w| w.trim().to_lowercase())
    };
    match word("action").as_deref() {
        Some("control") => !word("do").is_some_and(|d| LOOP_CONTROL_OWN.contains(&d.as_str())),
        Some(action) => !LOOP_ACTIONS_OPEN_TO_THE_MODEL.contains(&action),
        None => true,
    }
}

/// Stamps a call of the `loop` tool with the origin of the turn that proposed
/// it, replacing whatever the model sent under that name, so the tool decides
/// by the machine's fact and not by a process flag (SL-SPEC-014 AUT-1).
pub fn stamp(origin: TurnOrigin, tool: &str, args: &mut serde_json::Value) {
    if tool != LOOP_TOOL {
        return;
    }
    if let Some(object) = args.as_object_mut() {
        object.insert(
            sven_vocab::loop_calls::TURN_ORIGIN_ARG.into(),
            json!(origin),
        );
    }
}

/// Removes from `effects` every call the turn's origin may not make,
/// answering each with its refusal in the next request. Returns the effects
/// left to run and whether every pending call is now settled (the caller then
/// issues the next request itself).
pub fn withhold(ctx: &mut Context, effects: Vec<Effect>) -> (Vec<Effect>, bool) {
    let origin = current(ctx);
    if origin == TurnOrigin::Person {
        return (effects, false);
    }
    let mut ls = LoopState::load(ctx);
    let mut kept = Vec::with_capacity(effects.len());
    let mut withheld = false;
    for effect in effects {
        match &effect {
            Effect::CallTool {
                call_id,
                name,
                args,
                ..
            } if refusal(origin, name, args).is_some() => {
                let why = refusal(origin, name, args).unwrap_or(REFUSAL);
                ls.pending.remove(call_id);
                ls.refusals
                    .insert(call_id.as_uuid().to_string(), why.to_string());
                withheld = true;
            }
            _ => kept.push(effect),
        }
    }
    let settled = withheld && ls.is_idle();
    ls.store(ctx);
    (kept, settled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Spec (SL-SPEC-014 11.4, AUT-1): a turn that a loop prompt started is
    /// refused the person-only tools, and every call of the `loop` tool that
    /// starts, resumes, cancels, closes, unblocks, reruns, stops a step or saves. It may
    /// read, edit unprotected steps, fill, report and pause.
    #[test]
    fn a_loop_turn_is_refused_what_only_a_person_may_do() {
        for tool in PERSON_ONLY_TOOLS {
            assert!(
                refusal(TurnOrigin::Loop, tool, &json!({})).is_some(),
                "{tool}"
            );
        }
        let refused = [
            json!({"action": "run", "name": "x"}),
            json!({"action": "start"}),
            json!({"action": "resume"}),
            json!({"action": "cancel"}),
            json!({"action": "close"}),
            json!({"action": "unblock"}),
            json!({"action": "resolve"}),
            json!({"action": "rerun"}),
            json!({"action": "save", "name": "x"}),
            json!({"action": "control", "do": "start"}),
            json!({"action": "control", "do": "resume"}),
            json!({"action": "control", "do": "rerun", "step": "a"}),
            json!({"action": "control", "do": "cancel"}),
            // "Stop here" blocks the running step: the person's (UNB-3).
            json!({"action": "stop", "step": "a"}),
            json!({"action": "stop_step", "step": "a"}),
            json!({"action": "control", "do": "stop", "step": "a"}),
            json!({"action": "control", "do": "stop_step", "step": "a"}),
            // Fail closed: a control call that names nothing known.
            json!({"action": "control"}),
            json!({"action": "control", "do": "something-new"}),
            json!({}),
            // An allowlist: what it does not name is the person's.
            json!({"action": "write", "from": "x"}),
            json!({"action": "search", "query": "x"}),
            json!({"action": "something-new"}),
            json!({"action": " Start "}),
            json!({"action": "control", "do": " START "}),
            json!({"action": "control", "do": ["pause"]}),
        ];
        for args in &refused {
            assert!(
                refusal(TurnOrigin::Loop, LOOP_TOOL, args).is_some(),
                "{args} should be refused in a loop's turn"
            );
        }
        let allowed = [
            json!({"action": "find", "query": "x"}),
            json!({"action": "read"}),
            json!({"action": "edit", "ops": []}),
            json!({"action": "fill", "name": "files", "value": []}),
            json!({"action": "report", "status": "done"}),
            json!({"action": "control", "do": "pause"}),
            json!({"action": " Read "}),
            json!({"action": "control", "do": " Pause "}),
        ];
        for args in &allowed {
            assert_eq!(
                refusal(TurnOrigin::Loop, LOOP_TOOL, args),
                None,
                "{args} is the model's own in a loop's turn"
            );
        }
        assert_eq!(refusal(TurnOrigin::Loop, "read_file", &json!({})), None);
    }

    /// Spec DON-8: in a loop's turn `update_goal` answers that a loop drives
    /// the thread and `report` is the call; in a person's turn it is as ever.
    #[test]
    fn update_goal_in_a_loop_turn_names_the_report_call() {
        let why = refusal(
            TurnOrigin::Loop,
            "update_goal",
            &json!({"status": "complete"}),
        )
        .expect("refused");
        assert!(why.contains("loop") && why.contains("report"), "{why}");
        assert_eq!(
            refusal(
                TurnOrigin::Person,
                "update_goal",
                &json!({"status": "complete"})
            ),
            None
        );
    }

    /// The person's own turn, and a notice's turn, keep what they had: the
    /// loop calls are the person's in the first, and a notice is refused only
    /// the setters.
    #[test]
    fn the_other_origins_keep_their_rules() {
        let start = json!({"action": "control", "do": "start"});
        assert_eq!(refusal(TurnOrigin::Person, LOOP_TOOL, &start), None);
        assert_eq!(refusal(TurnOrigin::Person, SET_GOAL_TOOL, &json!({})), None);
        // A notice's turn (a schedule, another session) is no more the
        // person than a loop's turn is, for the person-only loop actions.
        assert_eq!(
            refusal(TurnOrigin::Notice, LOOP_TOOL, &start),
            Some(LOOP_REFUSAL)
        );
        assert_eq!(
            refusal(TurnOrigin::Notice, LOOP_TOOL, &json!({"action": "save"})),
            Some(LOOP_REFUSAL)
        );
        assert_eq!(
            refusal(TurnOrigin::Notice, LOOP_TOOL, &json!({"action": "report"})),
            None
        );
        assert_eq!(
            refusal(TurnOrigin::Notice, SET_GOAL_TOOL, &json!({})),
            Some(REFUSAL)
        );
    }

    #[test]
    fn stamping_replaces_what_the_model_sent_and_touches_only_the_loop_tool() {
        let mut args = json!({"action": "read", "_turn_origin": "person"});
        stamp(TurnOrigin::Loop, LOOP_TOOL, &mut args);
        assert_eq!(args["_turn_origin"], "loop");
        let mut other = json!({"path": "x"});
        stamp(TurnOrigin::Loop, "read_file", &mut other);
        assert_eq!(other, json!({"path": "x"}));
    }

    #[test]
    fn the_origin_reads_and_writes_as_before_with_loop_added() {
        assert_eq!(
            serde_json::to_value(TurnOrigin::Loop).unwrap(),
            json!("loop")
        );
        assert_eq!(TurnOrigin::default(), TurnOrigin::Person);
    }
}
