// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent trajectories from which the exact
// prompt of every model request can be rebuilt, for its clients. If your team
// needs expertise in reproducible agent training data then you can procure
// our services by sending an email to info@swedishembedded.com.
//! Rebuilding the prompt every request of a trajectory was served, and
//! checking it against the digest the request recorded.
//!
//! Each request records `prompt_sha256` (and the system texts and tool
//! digests where they changed, with the definitions of tools sent for the
//! first time); a `context_rewritten` step whose history did not extend
//! records what was kept and what stood in for the rest. Within a segment a
//! request's history is the previous request's followed by every message
//! filed since: the users' words, the runtime's notices, the replies and the
//! results the model was shown. [`rebuild_served_prompts`] follows exactly
//! that and digests each prompt as [`sven_vocab::served_prompt`] defines.

use std::collections::HashSet;

use atif::{StepOrigin, TraceStep, Trajectory};
use serde_json::Value;
use sven_model::served::served_message;
use sven_model::ToolSchema;
use sven_vocab::served_prompt::{
    message_sha256, prompt_sha256, span_sha256, system_sha256, tools_sha256, ServedMessage,
};

use crate::step_request::{
    PROMPT_SHA256_KEY, SYSTEM_PROMPT_KEY, TOOL_DEFINITIONS_KEY, TOOL_DIGESTS_KEY,
};
use crate::steps_view::{agent_step_messages, message_body_to_text};

/// `extra.sven` key of a rewrite step: how many leading messages of the
/// previous request's history the next request kept.
pub const KEPT_KEY: &str = "kept";
/// `extra.sven` key of a rewrite step: the digest of the replaced span.
pub const REPLACED_SHA256_KEY: &str = "replaced_sha256";
/// `extra.sven` key of a rewrite step: what followed the kept messages.
pub const REPLACEMENT_KEY: &str = "replacement";

/// One request's recorded digest and the digest of the prompt rebuilt for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebuiltPrompt {
    /// The step the request's response was filed on.
    pub step_id: u64,
    /// The request's place among the step's requests.
    pub request: usize,
    /// What the request recorded.
    pub recorded: String,
    /// The digest of the rebuilt prompt, or why it cannot be rebuilt.
    pub rebuilt: Result<String, String>,
}

impl RebuiltPrompt {
    /// Whether the rebuilt prompt is the one the request recorded.
    #[must_use]
    pub fn matches(&self) -> bool {
        self.rebuilt.as_deref() == Ok(self.recorded.as_str())
    }
}

/// A history rewrite waiting for the request it applies to.
struct Rewrite {
    kept: usize,
    replaced: String,
    replacement: Vec<ServedMessage>,
}

#[derive(Default)]
struct Rebuilder {
    system: Option<Vec<String>>,
    tools: Option<Vec<String>>,
    defined: HashSet<String>,
    /// The previous request's history, as message digests.
    history: Option<Vec<String>>,
    /// Messages filed since the previous request.
    filed: Vec<ServedMessage>,
    rewrite: Option<Rewrite>,
    /// Why every later request cannot be rebuilt.
    broken: Option<String>,
}

/// Every request of `trajectory` that recorded a served-prompt digest, in
/// order, with the digest of the prompt rebuilt from the steps before it.
#[must_use]
pub fn rebuild_served_prompts(trajectory: &Trajectory) -> Vec<RebuiltPrompt> {
    let mut rebuilder = Rebuilder::default();
    let mut out = Vec::new();
    for step in &trajectory.steps {
        rebuilder.step(step, &mut out);
    }
    out
}

impl Rebuilder {
    fn step(&mut self, step: &TraceStep, out: &mut Vec<RebuiltPrompt>) {
        let sven = step.extra.as_ref().and_then(|e| e.get("sven"));
        match step.source {
            StepOrigin::System => {
                if let Some(cause) = sven.and_then(|s| s.get("rewritten")) {
                    self.rewritten(step.step_id, cause, sven);
                } else if sven.and_then(|s| s.get("origin")).and_then(Value::as_str)
                    == Some(sven_vocab::notice::ORIGIN)
                {
                    // A notice is a user-role message the model was shown.
                    if let Some(text) = message_body_to_text(&step.message) {
                        self.filed.push(ServedMessage::User { text });
                    }
                }
            }
            StepOrigin::User => {
                if let Some(text) = message_body_to_text(&step.message) {
                    if !text.is_empty() {
                        self.filed.push(ServedMessage::User { text });
                    }
                }
            }
            StepOrigin::Agent => {
                for (index, request) in step_requests(step).into_iter().enumerate() {
                    if let Some(recorded) = request.get(PROMPT_SHA256_KEY).and_then(Value::as_str) {
                        out.push(RebuiltPrompt {
                            step_id: step.step_id,
                            request: index,
                            recorded: recorded.to_string(),
                            rebuilt: self.request(request),
                        });
                    }
                }
                self.filed
                    .extend(agent_step_messages(step).iter().filter_map(served_message));
            }
        }
    }

    fn rewritten(&mut self, step_id: u64, cause: &Value, sven: Option<&Value>) {
        let field = |key: &str| sven.and_then(|s| s.get(key));
        let kept = field(KEPT_KEY).and_then(Value::as_u64);
        let replaced = field(REPLACED_SHA256_KEY).and_then(Value::as_str);
        let replacement = field(REPLACEMENT_KEY)
            .and_then(|r| serde_json::from_value::<Vec<ServedMessage>>(r.clone()).ok());
        match (kept, replaced, replacement) {
            (Some(kept), Some(replaced), Some(replacement)) => {
                self.rewrite = Some(Rewrite {
                    kept: usize::try_from(kept).unwrap_or(usize::MAX),
                    replaced: replaced.to_string(),
                    replacement,
                });
            }
            // A system prompt or tool list that changed leaves the history
            // extending; only a history rewrite needs its replacement.
            _ if cause.as_str() != Some("history") => {}
            _ => {
                self.broken = Some(format!(
                    "step {step_id} rewrote the history without recording what replaced it"
                ));
            }
        }
    }

    fn request(&mut self, request: &Value) -> Result<String, String> {
        if let Some(system) = request.get(SYSTEM_PROMPT_KEY) {
            self.system = Some(
                serde_json::from_value(system.clone())
                    .map_err(|e| format!("system prompt is not a list of texts: {e}"))?,
            );
        }
        for definition in request
            .get(TOOL_DEFINITIONS_KEY)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let schema = ToolSchema {
                name: field_text(definition, "name"),
                description: field_text(definition, "description"),
                parameters: definition.get("parameters").cloned().unwrap_or(Value::Null),
                is_mcp: false,
            };
            self.defined
                .insert(sven_model::manifest::tool_digest(&schema));
        }
        if let Some(tools) = request.get(TOOL_DIGESTS_KEY) {
            self.tools = Some(
                serde_json::from_value(tools.clone())
                    .map_err(|e| format!("tool digests are not a list: {e}"))?,
            );
        }
        let filed: Vec<String> = self.filed.drain(..).map(|m| message_sha256(&m)).collect();
        let rewrite = self.rewrite.take();
        if let Some(why) = &self.broken {
            return Err(why.clone());
        }
        let history = match (self.history.take(), rewrite) {
            (Some(before), Some(rewrite)) => {
                let kept = before
                    .get(..rewrite.kept)
                    .ok_or("the rewrite kept more messages than the history held")?;
                if span_sha256(&before[rewrite.kept..]) != rewrite.replaced {
                    return Err("the replaced span is not what the history held".into());
                }
                let mut history = kept.to_vec();
                history.extend(rewrite.replacement.iter().map(message_sha256));
                history
            }
            (Some(mut before), None) => {
                before.extend(filed);
                before
            }
            // The first request: everything filed so far.
            (None, _) => filed,
        };
        self.history = Some(history.clone());
        let system = self
            .system
            .as_ref()
            .ok_or("no system prompt was recorded before this request")?;
        let tools = self
            .tools
            .as_ref()
            .ok_or("no tool list was recorded before this request")?;
        if let Some(missing) = tools.iter().find(|d| !self.defined.contains(*d)) {
            return Err(format!("no definition was recorded for tool {missing}"));
        }
        Ok(prompt_sha256(
            &system_sha256(system),
            &tools_sha256(tools),
            &history,
        ))
    }
}

fn field_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The request records of an agent step: each entry of `extra.sven.requests`
/// when it holds several, else the step's own row.
fn step_requests(step: &TraceStep) -> Vec<&Value> {
    let Some(sven) = step
        .metrics
        .as_ref()
        .and_then(|m| m.extra.as_ref())
        .and_then(|e| e.get("sven"))
    else {
        return Vec::new();
    };
    match sven.get("requests").and_then(Value::as_array) {
        Some(list) => list.iter().collect(),
        None => vec![sven],
    }
}
