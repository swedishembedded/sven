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

/// Removes from `effects` every person-only call a turn not started by the
/// person proposed, answering each with [`REFUSAL`] in the next request.
/// Returns the effects left to run and whether every pending call is now
/// settled (the caller then issues the next request itself).
pub fn withhold(ctx: &mut Context, effects: Vec<Effect>) -> (Vec<Effect>, bool) {
    if current(ctx) == TurnOrigin::Person {
        return (effects, false);
    }
    let mut ls = LoopState::load(ctx);
    let mut kept = Vec::with_capacity(effects.len());
    let mut withheld = false;
    for effect in effects {
        match &effect {
            Effect::CallTool { call_id, name, .. }
                if PERSON_ONLY_TOOLS.contains(&name.as_str()) =>
            {
                ls.pending.remove(call_id);
                ls.refusals
                    .insert(call_id.as_uuid().to_string(), REFUSAL.to_string());
                withheld = true;
            }
            _ => kept.push(effect),
        }
    }
    let settled = withheld && ls.is_idle();
    ls.store(ctx);
    (kept, settled)
}
