// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents whose delegation the person controls
// for its clients. If your team needs expertise in bounding what AI agents
// spend on sub-agents then you can procure our services by sending an email to
// info@swedishembedded.com.

//! The session's sub-agent policy where it is enforced: the model each
//! sub-agent runs on and how many run at once, decided here for every `task`
//! call (`plan_tasks` children included, which are `task` calls), whatever
//! the model asked for. Set by `set_subagent_policy`, which the kernel runs
//! only in a turn the person started (`turn_origin`).

use std::sync::Mutex;

use async_trait::async_trait;
use serde_json::{json, Value};
use sven_tool_api::tool::{Tool, ToolCall, ToolOutput};
use sven_tool_api::{ApprovalPolicy, ToolCapability};
use sven_vocab::subagents::{Parallel, SubagentPolicy, SET_SUBAGENT_POLICY_TOOL};

/// A session's sub-agent policy and the sub-agents running under it.
#[derive(Debug)]
pub struct SessionSubagents {
    /// The policy a reset returns to (the configuration's).
    configured: SubagentPolicy,
    state: Mutex<(SubagentPolicy, u32)>,
    freed: tokio::sync::Notify,
}

impl Default for SessionSubagents {
    fn default() -> Self {
        Self::new(SubagentPolicy::default())
    }
}

/// Holds one of the places [`SessionSubagents::permit`] counts until dropped.
pub struct Permit<'a> {
    owner: &'a SessionSubagents,
    /// It waited for another sub-agent to finish first.
    pub waited: bool,
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.owner.state.lock() {
            state.1 = state.1.saturating_sub(1);
        }
        self.owner.freed.notify_waiters();
    }
}

impl SessionSubagents {
    #[must_use]
    pub fn new(configured: SubagentPolicy) -> Self {
        Self {
            state: Mutex::new((configured.clone(), 0)),
            configured,
            freed: tokio::sync::Notify::new(),
        }
    }

    #[must_use]
    pub fn policy(&self) -> SubagentPolicy {
        self.state.lock().map(|s| s.0.clone()).unwrap_or_default()
    }

    pub fn set(&self, policy: SubagentPolicy) {
        if let Ok(mut state) = self.state.lock() {
            state.0 = policy;
        }
        // A raised limit lets waiting sub-agents start.
        self.freed.notify_waiters();
    }

    pub fn reset(&self) {
        self.set(self.configured.clone());
    }

    /// A place for one more sub-agent: at once while fewer than the limit
    /// run, else once one finishes. `Err` when the policy allows none.
    pub async fn permit(&self) -> Result<Permit<'_>, String> {
        let mut waited = false;
        loop {
            let freed = self.freed.notified();
            {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| "the sub-agent policy is unavailable".to_string())?;
                let free = match state.0.max_parallel {
                    Parallel::Limit(0) => return Err(
                        "the person allowed no sub-agents in this session; do the work yourself"
                            .into(),
                    ),
                    Parallel::Limit(n) => state.1 < n,
                    Parallel::Unlimited => true,
                };
                if free {
                    state.1 += 1;
                    return Ok(Permit {
                        owner: self,
                        waited,
                    });
                }
            }
            waited = true;
            freed.await;
        }
    }

    /// The model a sub-agent of `mode` runs on: the one asked for, else the
    /// policy's for its mode, else its persona's, else the session's; held to
    /// the policy's models. `Err` names the allowed ones when the model asked
    /// for is not among them; one chosen by default that is not is replaced by
    /// the first allowed.
    pub fn model_for(
        &self,
        asked: Option<String>,
        mode: &str,
        persona: Option<String>,
        session: Option<String>,
    ) -> Result<Option<String>, String> {
        let policy = self.policy();
        let explicit = asked.is_some();
        let chosen = asked
            .or_else(|| policy.mode_models.get(mode).cloned())
            .or(persona)
            .or(session);
        let Some(allowed) = &policy.models else {
            return Ok(chosen);
        };
        let ok = |model: &str| allowed.iter().any(|a| same_model(a, model));
        match chosen {
            Some(model) if ok(&model) => Ok(Some(model)),
            Some(model) if explicit => Err(format!(
                "the person allows sub-agents only on {}; `{model}` is not one of them",
                allowed.join(", ")
            )),
            _ => allowed
                .first()
                .cloned()
                .map(Some)
                .ok_or_else(|| "the person allowed no model for sub-agents".to_string()),
        }
    }
}

/// Whether two model names name the same model: equal ignoring case, or one
/// the other without its `provider/` prefix.
fn same_model(a: &str, b: &str) -> bool {
    let bare = |s: &str| {
        s.rsplit_once('/')
            .map_or(s, |(_, m)| m)
            .to_ascii_lowercase()
    };
    a.eq_ignore_ascii_case(b) || bare(a) == bare(b)
}

/// Sets the session's sub-agent policy, as the person asked.
pub struct SetSubagentPolicyTool {
    subagents: std::sync::Arc<SessionSubagents>,
}

impl SetSubagentPolicyTool {
    #[must_use]
    pub fn new(subagents: std::sync::Arc<SessionSubagents>) -> Self {
        Self { subagents }
    }
}

/// The policy the arguments set, from `current`.
fn apply(current: &SubagentPolicy, args: &Value) -> Result<SubagentPolicy, String> {
    let mut policy = current.clone();
    if let Some(models) = args.get("models") {
        policy.models = match models {
            Value::Null => None,
            Value::Array(list) => Some(
                list.iter()
                    .map(|m| {
                        m.as_str()
                            .map(str::trim)
                            .filter(|m| !m.is_empty())
                            .map(str::to_string)
                    })
                    .collect::<Option<Vec<_>>>()
                    .ok_or("`models` is a list of model names")?,
            ),
            _ => return Err("`models` is a list of model names, or null for any".into()),
        };
    }
    if let Some(per_mode) = args.get("mode_models") {
        let map = per_mode
            .as_object()
            .ok_or("`mode_models` maps a mode or persona name to a model")?;
        for (mode, model) in map {
            match model {
                Value::Null => {
                    policy.mode_models.remove(mode);
                }
                Value::String(model) if !model.trim().is_empty() => {
                    policy
                        .mode_models
                        .insert(mode.clone(), model.trim().to_string());
                }
                _ => return Err("`mode_models` maps a mode or persona name to a model".into()),
            }
        }
    }
    if let Some(parallel) = args.get("max_parallel") {
        policy.max_parallel = match parallel {
            Value::String(s) if s == "unlimited" => Parallel::Unlimited,
            Value::Number(n) => Parallel::Limit(
                n.as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("`max_parallel` is a whole number, or \"unlimited\"")?,
            ),
            _ => return Err("`max_parallel` is a whole number, or \"unlimited\"".into()),
        };
    }
    Ok(policy)
}

#[async_trait]
impl Tool for SetSubagentPolicyTool {
    fn name(&self) -> &str {
        SET_SUBAGENT_POLICY_TOOL
    }
    /// The policy it sets is the session's, for its `task` tool.
    fn needs_session(&self) -> bool {
        true
    }

    fn summary(&self) -> &str {
        "Set which models sub-agents use and how many run at once, as the person asked."
    }

    fn description(&self) -> &str {
        "Only when the person says which models sub-agents may use, which model a mode uses, or how many run at \
         once. Give only what changed; `max_parallel`: a number (0: none) or \"unlimited\"; `models: null`: any."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "models": { "type": ["array", "null"], "items": { "type": "string" } },
                "mode_models": { "type": "object", "description": "mode or persona -> model; null removes" },
                "max_parallel": { "type": ["integer", "string"] },
                "reset": { "type": "boolean" }
            },
            "additionalProperties": false
        })
    }

    fn default_policy(&self) -> ApprovalPolicy {
        ApprovalPolicy::Auto
    }

    /// Nothing outside the session changes.
    fn kernel_capability(&self) -> ToolCapability {
        ToolCapability::ReadFile
    }

    async fn execute(&self, call: &ToolCall) -> ToolOutput {
        if call.args.get("reset").and_then(Value::as_bool) == Some(true) {
            self.subagents.reset();
        } else {
            match apply(&self.subagents.policy(), &call.args) {
                Ok(policy) => self.subagents.set(policy),
                Err(e) => return ToolOutput::err(&call.id, e),
            }
        }
        ToolOutput::ok(&call.id, self.subagents.policy().describe())
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
