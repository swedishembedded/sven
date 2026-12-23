// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent trajectories from which the exact
// prompt of every model request can be rebuilt, for its clients. If your team
// needs expertise in reproducible agent training data then you can procure
// our services by sending an email to info@swedishembedded.com.
//! The opt-in strict check: everything [`super::validate_trajectory`]
//! checks, and that every request's served prompt can be rebuilt.
//!
//! A trajectory written before sven recorded served prompts still passes the
//! default check; only a consumer that needs to rebuild prompts asks for this
//! one, and it refuses such a trajectory.

use serde_json::Value;

use super::{validate_trajectory, ValidationError};
use crate::model::{StepOrigin, TraceStep, Trajectory, SVEN_EXTRA_KEY};

/// [`validate_trajectory`], and that every request of the trajectory (and of
/// each embedded subagent trajectory) records what rebuilds the prompt it was
/// served:
///
/// - each request record (an agent step's `metrics.extra.sven`, or each entry
///   of its `requests`) has `prompt_sha256`;
/// - the first request has `system_prompt` and `tool_digests`, and the first
///   request after a `system` or `tools` rewrite has the one rewritten;
/// - a step that rewrote the history (`extra.sven.rewritten: "history"`) has
///   `kept`, `replaced_sha256` and `replacement`.
///
/// # Errors
///
/// Every violation found, as [`validate_trajectory`] reports them.
pub fn validate_trajectory_strict(trajectory: &Trajectory) -> Result<(), Vec<ValidationError>> {
    let mut errors = validate_trajectory(trajectory).err().unwrap_or_default();
    check_served_prompts(trajectory, &mut errors);
    for (index, child) in trajectory
        .subagent_trajectories
        .iter()
        .flatten()
        .enumerate()
    {
        let mut inner = Vec::new();
        check_served_prompts(child, &mut inner);
        errors.extend(inner.into_iter().map(|inner| ValidationError::Nested {
            index,
            inner: Box::new(inner),
        }));
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn check_served_prompts(trajectory: &Trajectory, errors: &mut Vec<ValidationError>) {
    // What the next request must name because it changed (or was never said).
    let mut owed: Vec<&'static str> = vec!["system_prompt", "tool_digests"];
    for step in &trajectory.steps {
        let sven = step.extra.as_ref().and_then(|e| e.get(SVEN_EXTRA_KEY));
        let mut missing = |field| {
            errors.push(ValidationError::ServedPromptUnrecorded {
                step_id: step.step_id,
                field,
            });
        };
        if step.source == StepOrigin::System {
            match sven
                .and_then(|s| s.get("rewritten"))
                .and_then(Value::as_str)
            {
                Some("history") => {
                    let field = |key| sven.and_then(|s| s.get(key));
                    if !field("kept").is_some_and(Value::is_u64) {
                        missing("kept");
                    }
                    if !field("replaced_sha256").is_some_and(Value::is_string) {
                        missing("replaced_sha256");
                    }
                    if !field("replacement").is_some_and(Value::is_array) {
                        missing("replacement");
                    }
                }
                Some("system") => owed.push("system_prompt"),
                Some("tools") => owed.push("tool_digests"),
                _ => {}
            }
            continue;
        }
        for request in requests(step) {
            if !request.get("prompt_sha256").is_some_and(Value::is_string) {
                missing("prompt_sha256");
            }
            for field in std::mem::take(&mut owed) {
                if !request.get(field).is_some_and(Value::is_array) {
                    missing(field);
                }
            }
        }
    }
}

/// The request records of an agent step: each entry of `extra.sven.requests`
/// when it holds several, else the step's own row; none for a step that made
/// no request.
fn requests(step: &TraceStep) -> Vec<&Value> {
    let Some(metrics) = step.metrics.as_ref() else {
        return Vec::new();
    };
    let sven = metrics.extra.as_ref().and_then(|e| e.get(SVEN_EXTRA_KEY));
    match sven
        .and_then(|s| s.get("requests"))
        .and_then(Value::as_array)
    {
        Some(list) => list.iter().collect(),
        None => vec![sven.unwrap_or(&Value::Null)],
    }
}
