// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! What one model request asks for: the [`CompletionRequest`] sent to a
//! provider and the controls it carries (sampling, tool choice, response
//! format). Built from the message vocabulary in `types`; the
//! [`PromptManifest`] that describes it is kept beside it, never sent.
use serde::{Deserialize, Serialize};

use crate::{Message, PromptManifest, SamplingControl, SamplingControls, ToolSchema};

/// How the model should constrain its response format.
///
/// Used by drivers that support structured output (OpenAI / OpenRouter
/// `response_format`).  Providers that do not support it ignore the field; the
/// caller is expected to *also* describe the schema in the prompt and always
/// post-parse the result, so structured output works uniformly across drivers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResponseFormat {
    /// Constrain output to a syntactically valid JSON object (no schema).
    JsonObject,
    /// Constrain output to a specific JSON schema (OpenAI strict mode).
    JsonSchema {
        /// A short name identifying the schema (required by OpenAI).
        name: String,
        /// The JSON Schema the response must conform to.
        schema: serde_json::Value,
        /// The server holds the answer to the schema. Set by the model
        /// layer from the model's facts ([`crate::ModelFacts::apply`]); a
        /// caller leaves it `false`.
        #[serde(default)]
        strict: bool,
    },
}

/// Sampling controls for one completion.
///
/// Every field is optional: `None` leaves the choice to the provider's own
/// configuration. The values are recorded with the trajectory so a run can be
/// reproduced or scored later, which is why a `seed` is carried at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SamplingParams {
    /// Softmax temperature; overrides the driver's configured temperature.
    pub temperature: Option<f64>,
    /// Nucleus-sampling mass.
    pub top_p: Option<f64>,
    /// Number of highest-probability tokens kept before sampling.
    pub top_k: Option<u32>,
    /// Seed for deterministic sampling on providers that honour one.
    pub seed: Option<u64>,
}

impl SamplingParams {
    /// The controls these parameters set.
    #[must_use]
    pub fn controls(&self) -> SamplingControls {
        [
            (self.temperature.is_some(), SamplingControl::Temperature),
            (self.top_p.is_some(), SamplingControl::TopP),
            (self.top_k.is_some(), SamplingControl::TopK),
            (self.seed.is_some(), SamplingControl::Seed),
        ]
        .into_iter()
        .filter_map(|(set, control)| set.then_some(control))
        .collect()
    }
}

/// A request asked for sampling controls its provider does not honour, and
/// the configuration does not allow sending them best-effort: the request
/// was refused rather than sent with them silently ignored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SamplingRefused {
    /// The model the request was for.
    pub model: String,
    /// The controls it does not honour.
    pub controls: SamplingControls,
}

impl std::fmt::Display for SamplingRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} does not honour the sampling control(s) {}, so the request was refused rather \
             than sent with them ignored; leave them unset, use a provider that honours them, \
             or set `model.sampling_best_effort: true` to send them without that guarantee",
            self.model, self.controls
        )
    }
}

impl std::error::Error for SamplingRefused {}

/// Whether the model may call the tools a request offers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolChoice {
    /// The model decides (the providers' default).
    #[default]
    Auto,
    /// The tools are offered - so that the request shares its prompt prefix
    /// with the requests that use them - but the model must not call one.
    None,
}

/// Request sent to a model provider.
///
/// Serializable so a request can be recorded exactly as sent and replayed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CompletionRequest {
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSchema>,
    pub stream: bool,
    /// Stable session identifier forwarded to providers that support an
    /// explicit cache key (e.g. OpenRouter's `prompt_cache_key`).  Using
    /// the same key across all requests in a session encourages the provider
    /// to reuse its prefix KV-cache for identical prefixes even when
    /// automatic prefix caching would not otherwise trigger.
    ///
    /// Providers that do not use this field (OpenAI, Anthropic, Google, ...)
    /// silently ignore it.
    pub cache_key: Option<String>,
    /// Optional per-request override for max output tokens (e.g. for short
    /// title generation). When set, providers use this instead of their
    /// configured default for this request only.
    pub max_output_tokens_override: Option<u32>,
    /// `max_output_tokens_override` is no limit anyone set, only the room this
    /// prompt is estimated to leave of the context window. A driver whose
    /// server ends an unlimited reply at its own context (OpenAI-compatible
    /// servers, brain over D-Bus) then sends no limit and leaves the exact
    /// count to the server; one whose API requires a limit sends the estimate.
    #[serde(default)]
    pub output_limit_is_room: bool,
    /// Number of "core" (non-MCP) tools at the start of `tools`.
    ///
    /// When > 0 and `tools.len() > core_tool_count`, the Anthropic provider
    /// places a cache breakpoint after `tools[core_tool_count - 1]` (BP1) and
    /// another after `tools.last()` (BP2).  When 0, only one breakpoint is
    /// placed at the end of the entire tools list (existing behavior).
    pub core_tool_count: usize,
    /// Optional structured-output constraint.
    ///
    /// When set, drivers that support it (OpenAI / OpenRouter) add a
    /// `response_format` field to the request body so the model returns valid
    /// JSON (optionally matching a schema).  Drivers that do not support it
    /// ignore the field; callers must always post-parse to stay portable.
    pub response_format: Option<ResponseFormat>,
    /// Sampling controls for this request (see [`SamplingParams`]).
    pub sampling: SamplingParams,
    /// Switches the model's reasoning on or off for this request, on servers
    /// whose chat template has the switch (`chat_template_kwargs.enable_
    /// thinking`). `None` leaves the configured behaviour; providers without
    /// the switch ignore it.
    pub enable_thinking: Option<bool>,
    /// The most tokens the model may spend thinking in this response. A
    /// server that forces the end of the reasoning at that point (and then
    /// lets the model answer) is sent it; providers without it ignore it,
    /// and the turn's own runaway guard still applies.
    pub thinking_budget: Option<u32>,
    /// Whether the model may call the offered tools. Only a provider that
    /// answers `true` to [`crate::ModelProvider::supports_tool_choice_none`] is sent
    /// [`ToolChoice::None`].
    pub tool_choice: ToolChoice,
    /// Ask the provider for the sampled token ids and their log-probabilities.
    ///
    /// Providers that cannot supply them ignore the flag and emit no
    /// [`ResponseEvent::Tokens`](crate::ResponseEvent::Tokens); consumers must treat absence as "unknown".
    pub want_logprobs: bool,
    /// With `want_logprobs`: also ask for the `K` most probable token ids and their log-probabilities at every
    /// generated position ([`ResponseEvent::TopTokens`](crate::ResponseEvent::TopTokens)). A provider that cannot supply them refuses the
    /// request; a response that lacks them is an error of the turn, never an empty field.
    pub top_logprobs: Option<u32>,
    /// With `want_logprobs`: ask for the set the sampler drew each generated token from, at most this many ids per
    /// position (1..=[`sven_vocab::MAX_SAMPLER_SUPPORT`]), as [`ResponseEvent::SamplerSupport`](crate::ResponseEvent::SamplerSupport). A provider that
    /// cannot supply it refuses the request; a response that lacks it is an error of the turn.
    pub sampler_support: Option<u32>,
    /// What this request is made of, with hashes (see [`crate::manifest`]).
    ///
    /// For the record only: it is serialized into a recorded request and
    /// never sent to a provider. `None` when nothing described the request.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<PromptManifest>,
    /// The trace context this request is sent under (its own span, a child of
    /// the turn's). HTTP drivers send it as `traceparent` and `tracestate`.
    ///
    /// For correlation only: never serialized, so a recorded request does not
    /// tie a trace id to the prompt it holds.
    #[serde(skip)]
    pub trace: Option<sven_vocab::TraceContext>,
}
