// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The single-turn request a machine hands the kernel inside
//! `Effect::CallLlm`: pure data, so a machine can build one without
//! depending on the model or executor layers.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The JSON `kind` tag that selects the single-turn streaming engine.
pub const TURN_KIND: &str = "turn";

/// The key under which a turn request carries the session's loaded tools; the
/// serialised name of [`TurnRequest::active_tools`].
pub const ACTIVE_TOOLS_KEY: &str = "active_tools";

/// The key under which a turn request carries the session's active
/// instructions; the serialised name of [`TurnRequest::active_instructions`].
pub const ACTIVE_INSTRUCTIONS_KEY: &str = "active_instructions";

/// The key under which a turn request carries the label of the state it was
/// emitted in; the serialised name of [`TurnRequest::state`].
pub const STATE_KEY: &str = "state";

/// The origin a steering message's user turn carries
/// ([`TurnRequest::origin`]): what the person sent while the turn ran,
/// delivered at its next model request.
pub const STEER_ORIGIN: &str = "steer";

/// The name of the internal signal that carries a [`Steering`] to a running
/// loop (`Event::Internal(Custom { name: STEER_SIGNAL, payload })`).
pub const STEER_SIGNAL: &str = "steer";

/// A message the person sent while the turn was running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Steering {
    pub text: String,
    /// Files to load into the message, as `TurnRequest::attachments`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
}

impl Steering {
    /// The steering a `STEER_SIGNAL`'s payload carries, if it is one.
    #[must_use]
    pub fn from_payload(payload: &Value) -> Option<Self> {
        serde_json::from_value::<Self>(payload.clone())
            .ok()
            .filter(|s| !s.text.trim().is_empty() || !s.attachments.is_empty())
    }
}

/// The origin of a user turn a person typed into an interactive session
/// (`extra.sven.origin` of its trajectory step), as distinct from the prompt
/// the session was started with.
pub const HUMAN_ORIGIN: &str = "human";

/// A request for the HSM to run a **single streaming turn**: stream the model
/// against a conversation thread, collect proposed tool calls, and post
/// `sven_hsm::Event::LlmTurnComplete` back to the machine.
///
/// The executor (TurnExecutor) handles all I/O, appends the assistant turn to
/// the store, annotates each proposed tool call with its capability, and
/// registers `call_id → thread` in the shared registry.  The machine itself
/// stays pure and only sees the completion event.
///
/// Serialised into `sven_hsm::Effect::CallLlm`'s opaque `request` value with
/// an added `kind: "turn"` discriminator (see [`to_value`]).
///
/// [`to_value`]: TurnRequest::to_value
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct TurnRequest {
    /// Stable thread id (e.g. `"chat"`, `"discovery"`).
    pub thread: String,
    /// Optional user-turn instruction to append to the thread before streaming.
    ///
    /// When set, `TurnExecutor` calls
    /// `store.append(thread, Message::user(instruction))` before taking the
    /// snapshot, so the machine can initiate the first turn simply by putting
    /// the user's text here rather than managing the ThreadStore directly.
    #[serde(default)]
    pub instruction: String,
    /// Names of the tools this turn is allowed to call.
    ///
    /// When empty AND `all_tools_mode` is set, the executor resolves the full
    /// tool set for the given mode string.
    #[serde(default)]
    pub tools: Vec<String>,
    /// When non-empty and `tools` is empty, resolves all tools for this mode
    /// name (e.g. `"agent"`, `"code"`) via `ToolRegistry::schemas_for_mode`.
    #[serde(default)]
    pub all_tools_mode: String,
    /// Tools the session has loaded, in load order, on top of whatever the
    /// request's `tools` or `all_tools_mode` selects.
    ///
    /// Not set by machines: the kernel copies the session's loaded-tool set
    /// onto every turn request as it leaves a transition (see
    /// `Context::active_tools`), so a machine neither tracks nor forgets it.
    /// Meaningful only when tools are disclosed on demand.
    #[serde(default)]
    pub active_tools: Vec<String>,
    /// Ids of the skills, subagents and knowledge documents the session has
    /// activated, in activation order.
    ///
    /// Not set by machines: the kernel copies `Context::active_instructions`
    /// onto every turn request, like [`Self::active_tools`].
    #[serde(default)]
    pub active_instructions: Vec<String>,
    /// The label of the machine state the request was emitted in. Not set by
    /// machines: the kernel stamps it, so an executor can evaluate which
    /// instructions wait for that state.
    #[serde(default)]
    pub state: String,
    /// Optional JSON Schema for structured output (name under `schema_name`).
    #[serde(default)]
    pub schema: Value,
    /// Short name identifying the schema (for OpenAI strict mode).
    #[serde(default)]
    pub schema_name: String,
    /// The model to answer this turn, resolved by the host. One that cannot
    /// be set up fails the turn; the default model never stands in for it.
    #[serde(default)]
    pub model: Option<String>,
    /// Maximum tool-call rounds before a forced wrap-up turn.
    #[serde(default)]
    pub max_tool_rounds: Option<u32>,
    /// Tool calls the machine answered itself - refused before they ran, or
    /// served by the machine (a harness's variable tools) - with the result
    /// the model reads, keyed by the kernel's call id. The executor appends
    /// each to the thread before the model is called: a history with a tool
    /// call and no result is invalid.
    #[serde(default)]
    pub answered_calls: Vec<AnsweredCall>,
    /// The model role to answer this turn (a name the host maps to a
    /// provider). A role the host does not provide fails the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// What the instruction is, for the record: `task`, `follow_up`,
    /// `repair` or `correction`. Filed with the user turn it becomes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The system message to start the thread with. Used only when the thread
    /// has no turns yet; a conversation already under way keeps its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// How long the executor waits before asking the model: the backoff of a
    /// turn that is being asked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ms: Option<u64>,
    /// Decoding settings for this turn only, laid over the run's own.
    #[serde(default, skip_serializing_if = "TurnDecoding::is_empty")]
    pub decoding: TurnDecoding,
    /// Files sent with `instruction` as parts of the same user message:
    /// paths relative to the session's project root (a directory stands for
    /// the images and audio files directly in it). The executor loads them,
    /// as the `attach_file` tool would, so the model sees an image from the
    /// first message instead of only if it chooses to open it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// The machine that asked for this turn announces the end of the
    /// person's turn itself, once it is at rest, so the executor reports no
    /// `TurnComplete` for it. A reply without tool calls does not end a turn
    /// that the machine continues: a question it asks first, a failure it
    /// asks again after, or the next step of a standing goal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub machine_ends_turn: bool,
    /// On the conversation's own thread ([`crate::loop_calls::CONVERSATION_THREAD`]):
    /// what prompt of what attempt of what step this turn is, so the host
    /// that takes the turn writes the prompt into its thread as the loop's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_turn: Option<crate::loop_plan::LoopTurn>,
}

/// Sampling and thinking settings of one turn. Every field is optional; an
/// unset one leaves the run's (or the provider's) setting in place. The same
/// shape is recorded with each model request that used them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TurnDecoding {
    /// Softmax temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Nucleus-sampling mass.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    /// Number of highest-probability tokens kept before sampling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    /// Seed for providers that honour one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Whether the model reasons before answering, for servers whose chat
    /// template has the switch. Providers without it ignore the setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    /// The most thinking tokens before the turn is cut off as a runaway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// The most output tokens one response may ask for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// Seconds to wait for the server's first response before the turn fails.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_response_timeout: Option<u64>,
    /// The most wall-clock seconds the whole turn (all its rounds of the
    /// model's reply) may take before it is cut off. None: no bound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<u64>,
}

impl TurnDecoding {
    /// `true` when no setting is made.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A tool call the machine answered itself: a refusal, or a result it
/// computed without an executor.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnsweredCall {
    /// The kernel's id for the call (a `ToolCallId`'s UUID).
    pub call_id: String,
    /// The tool result, as the model should read it.
    pub content: String,
}

impl AnsweredCall {
    /// The answer to a call that was not run, saying why.
    #[must_use]
    pub fn refused(call_id: String, reason: &str) -> Self {
        Self {
            call_id,
            content: format!("The call was not run: {reason}."),
        }
    }
}

impl TurnRequest {
    /// Serialise to a [`serde_json::Value`] with the `kind: "turn"` tag added
    /// so the composite executor can route it.
    ///
    /// # Panics
    ///
    /// Panics only if serialisation fails, which cannot happen for this type.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut v = serde_json::to_value(self).expect("TurnRequest serialisation infallible");
        if let Some(obj) = v.as_object_mut() {
            obj.insert("kind".into(), Value::String(TURN_KIND.into()));
        }
        v
    }

    /// Deserialise from the opaque value carried by `Effect::CallLlm`.
    ///
    /// # Errors
    ///
    /// Returns an error if the value is not a valid [`TurnRequest`].
    pub fn from_value(v: Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value(v)
    }

    /// `true` if `request` carries the turn discriminator.
    #[must_use]
    pub fn is_turn(request: &Value) -> bool {
        request.get("kind").and_then(Value::as_str) == Some(TURN_KIND)
    }

    /// Whether `request` leaves the end of the turn to its machine (see
    /// [`TurnRequest::machine_ends_turn`]), read from the raw value so that a
    /// request that does not parse is answered the way its machine expects.
    #[must_use]
    pub fn ends_turn_by_machine(request: &Value) -> bool {
        request
            .get("machine_ends_turn")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}
