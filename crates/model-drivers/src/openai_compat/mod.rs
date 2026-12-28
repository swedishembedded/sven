// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Shared base implementation for OpenAI-compatible chat completion APIs.
//!
//! Roughly 25 providers speak the same `/chat/completions` + `/models` wire
//! format.  This module provides a single `OpenAICompatProvider` that every
//! such driver configures with its own defaults (URL, auth style, headers).
//!
//! # Auth styles
//! - `Bearer` - `Authorization: Bearer <key>` (most providers)
//! - `ApiKeyHeader` - `api-key: <key>` (Azure OpenAI)
//! - `None` - no authentication (local servers like Ollama / LM Studio)
//!
//! # Usage
//! Configure via [`crate::ModelConfig`] and call
//! `sven_model_drivers::from_config`. This module is `pub(crate)` - direct
//! construction is handled in `sven_model_drivers::from_config`.

mod error_frame;
mod models;
mod probe;
mod request;
mod stream;

pub(crate) use models::parse_models_response;

use probe::derive_server_root;
#[cfg(test)]
use request::build_openai_messages;
#[cfg(all(target_os = "linux", feature = "dbus"))]
pub(crate) use request::messages_text;
pub(crate) use request::{build_openai_messages_with, function_tool};
use stream::{decode_events, decode_whole};
/// Read by the D-Bus driver, which decodes the same reply fields.
#[cfg(all(target_os = "linux", feature = "dbus"))]
pub(crate) use stream::{policy_trace_events, served_identity};

#[cfg(test)]
use stream::parse_sse_chunk_test as parse_sse_chunk;
#[cfg(test)]
pub(crate) use stream::{drain_complete_sse_lines, drain_complete_sse_lines_bytes};
#[cfg(test)]
use sven_model::ResponseEvent;

use anyhow::{bail, Context};
use async_trait::async_trait;
use serde_json::{json, Value};
use tracing::debug;

use sven_model::{catalog::ModelCatalogEntry, CompletionRequest, DriverMeta, ResponseStream};

use crate::ModelConfig;
/// How to send the API key in HTTP requests. A request carries no
/// credential at all when there is no key (a local server, or an endpoint its
/// caller reaches by other means).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthStyle {
    /// `Authorization: Bearer <key>` - standard for most providers.
    Bearer,
    /// `api-key: <key>` - Azure OpenAI style.
    ApiKeyHeader,
}

/// OpenAI-compatible chat completion provider.
///
/// Used as the implementation for every provider that speaks the standard
/// `/v1/chat/completions` SSE streaming wire format.
pub struct OpenAICompatProvider {
    /// Provider id returned by `ModelProvider::name()`.
    driver_name: &'static str,
    /// Model id forwarded to the API.
    model: String,
    /// API key (pre-resolved from config or env).
    api_key: Option<String>,
    /// Full chat completions URL, e.g. `https://api.groq.com/openai/v1/chat/completions`.
    chat_url: String,
    /// Full models list URL (optional).  `None`: the provider lists no models.
    models_url: Option<String>,
    max_tokens: u32,
    temperature: Option<f32>,
    client: reqwest::Client,
    /// Additional HTTP headers (e.g. `HTTP-Referer` for OpenRouter).
    extra_headers: Vec<(String, String)>,
    auth_style: AuthStyle,
    /// Extra key-value pairs merged verbatim into the request body.
    ///
    /// Populated from `ModelConfig.driver_options`.  Use this to pass
    /// provider-specific parameters that sven does not model natively, e.g.:
    ///   • `parse_tool_calls: false` - disable llama.cpp grammar constraints
    ///     so the model can emit reasoning text alongside tool calls
    ///   • `reasoning_format: "deepseek"` - enable thinking extraction on
    ///     llama.cpp for reasoning-capable models (QwQ, DeepSeek-R1, Qwen3)
    extra_body: serde_json::Value,
    /// Server root URL for live property probing (e.g. `http://localhost:8080`).
    ///
    /// Derived from `base_url` in `new()` by stripping the `/v1` suffix.
    /// `None` when constructed via `with_full_chat_url` (no derivable root).
    /// Used by `probe_context_window()` to query `GET {server_root}/props`.
    server_root: Option<String>,
    /// Set once the server answered 400 to a request carrying
    /// `response_format` (it has no constrained decoding): later requests
    /// leave the field out. The caller post-parses a structured answer
    /// either way, so the constraint is an optimisation, not the contract.
    response_format_refused: std::sync::atomic::AtomicBool,
    /// Set once the server answered 400 naming `strict` to a request whose
    /// tools carried it: later requests send the tools plain.
    strict_tools_refused: std::sync::atomic::AtomicBool,
    /// Whether this server may be sent compressed bodies at all: only the
    /// sven service, until it refuses one (415).
    compression_offered: std::sync::atomic::AtomicBool,
    /// Whether a completion request goes gzip-compressed: once the server
    /// has said it takes gzip (`Accept-Encoding` on an answer, RFC 7694), so
    /// a service too old to read one is never sent one.
    compress_requests: std::sync::atomic::AtomicBool,
    /// Whether the server is a local one (brain, vLLM, llama.cpp): it gets the
    /// thinking controls even when the driver is `openai`, whose hosted API
    /// refuses them.
    local_endpoint: bool,
}

impl OpenAICompatProvider {
    /// Construct a provider from its full endpoint URLs and auth configuration.
    ///
    /// # Parameters
    /// - `driver_name` - stable id from the registry (e.g. `"groq"`)
    /// - `model` - model identifier forwarded to the API
    /// - `api_key` - pre-resolved key (may be `None` for local servers)
    /// - `base_url` - API base that ends **before** `/chat/completions`, e.g.
    ///   `https://api.groq.com/openai/v1`
    /// - `max_tokens` - `None` uses the catalog default or 4096
    /// - `temperature` - `None` defaults to the driver default temperature
    /// - `extra_headers` - additional `(name, value)` pairs sent on every request
    /// - `auth_style` - how the key is attached to requests
    /// - `extra_body` - JSON object merged verbatim into the request body
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        driver_name: &'static str,
        model: String,
        api_key: Option<String>,
        base_url: &str,
        max_tokens: Option<u32>,
        temperature: Option<f32>,
        extra_headers: Vec<(String, String)>,
        auth_style: AuthStyle,
        extra_body: serde_json::Value,
    ) -> Self {
        let base = base_url.trim_end_matches('/');
        Self {
            driver_name,
            model,
            api_key,
            chat_url: format!("{base}/chat/completions"),
            models_url: Some(format!("{base}/models")),
            max_tokens: max_tokens.unwrap_or(4096),
            temperature,
            client: crate::build_http_client(),
            extra_headers,
            auth_style,
            extra_body,
            server_root: Some(derive_server_root(base)),
            response_format_refused: std::sync::atomic::AtomicBool::new(false),
            strict_tools_refused: std::sync::atomic::AtomicBool::new(false),
            compression_offered: std::sync::atomic::AtomicBool::new(false),
            compress_requests: std::sync::atomic::AtomicBool::new(false),
            local_endpoint: crate::discovery::is_local_endpoint(base),
        }
    }

    /// The client for the registry driver `driver`, configured by its data:
    /// the headers it adds, the options it rewrites, the bearer key if one
    /// resolved. `base_url` is the resolved API root.
    #[must_use]
    pub fn for_driver(
        driver: &'static DriverMeta,
        cfg: &ModelConfig,
        api_key: Option<String>,
        base_url: &str,
        max_tokens: Option<u32>,
    ) -> Self {
        let extras = &driver.requests;
        let mut headers: Vec<(String, String)> = extras
            .headers
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect();
        for (option, header) in extras.headers_from_options {
            if let Some(value) = cfg.driver_options.get(option).and_then(|v| v.as_str()) {
                headers.push(((*header).into(), value.into()));
            }
        }
        // The conversation the calls are made for, as the service's media
        // calls name it (`config::SESSION_HEADER`).
        if let Some(session) = &cfg.session {
            headers.push((crate::config::SESSION_HEADER.into(), session.clone()));
        }
        let options = match extras.rewrite_options {
            Some(rewrite) => rewrite(cfg.driver_options.clone()),
            None => cfg.driver_options.clone(),
        };
        let provider = Self::new(
            driver.id,
            cfg.name.clone(),
            api_key,
            base_url,
            max_tokens,
            cfg.temperature,
            headers,
            AuthStyle::Bearer,
            options,
        );
        // The sven service takes a compressed body once it says so: the whole
        // conversation is sent with every step, and its JSON compresses
        // several times over.
        provider.compression_offered.store(
            driver.id == crate::sven_service::PROVIDER,
            std::sync::atomic::Ordering::Relaxed,
        );
        provider
    }

    /// A plain OpenAI-protocol endpoint named `openai`, for an embedder that
    /// has no configuration file: `api_key` is sent as a bearer token, and
    /// `None` sends no credential (an endpoint its caller reaches by other
    /// means, such as a page's same-origin endpoint under its session cookie).
    #[must_use]
    pub fn openai(model: String, api_key: Option<String>, base_url: &str) -> Self {
        Self::new(
            "openai",
            model,
            api_key,
            base_url,
            None,
            None,
            vec![],
            AuthStyle::Bearer,
            serde_json::Value::Null,
        )
    }

    /// Construct a provider from a **pre-built** chat completions URL.
    ///
    /// Use this when the full URL cannot be derived by appending
    /// `/chat/completions` to a base - e.g. Azure OpenAI, which encodes the
    /// deployment name and API version as path/query segments:
    /// `https://<resource>.openai.azure.com/openai/deployments/<deployment>/chat/completions?api-version=...`
    ///
    /// No `/models` URL is configured; the provider lists no models.
    #[allow(clippy::too_many_arguments)]
    pub fn with_full_chat_url(
        driver_name: &'static str,
        model: String,
        api_key: Option<String>,
        chat_url: impl Into<String>,
        max_tokens: Option<u32>,
        temperature: Option<f32>,
        extra_headers: Vec<(String, String)>,
        auth_style: AuthStyle,
        extra_body: serde_json::Value,
    ) -> Self {
        Self {
            driver_name,
            model,
            api_key,
            chat_url: chat_url.into(),
            models_url: None,
            max_tokens: max_tokens.unwrap_or(4096),
            temperature,
            client: crate::build_http_client(),
            extra_headers,
            auth_style,
            extra_body,
            server_root: None,
            response_format_refused: std::sync::atomic::AtomicBool::new(false),
            strict_tools_refused: std::sync::atomic::AtomicBool::new(false),
            compression_offered: std::sync::atomic::AtomicBool::new(false),
            compress_requests: std::sync::atomic::AtomicBool::new(false),
            local_endpoint: false,
        }
    }

    /// Attach this provider's auth to a request builder, matching the pattern
    /// used throughout this module (`list_models`, `complete`).
    /// Starts compressing request bodies once the server says it takes gzip
    /// (`Accept-Encoding` on an answer), if it may be sent them at all.
    fn learn_encodings(&self, headers: &reqwest::header::HeaderMap) {
        use std::sync::atomic::Ordering::Relaxed;
        if crate::compression::takes_gzip(headers) && self.compression_offered.load(Relaxed) {
            self.compress_requests.store(true, Relaxed);
        }
    }

    fn authed(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.api_key {
            Some(key) => match self.auth_style {
                AuthStyle::Bearer => req.bearer_auth(key),
                AuthStyle::ApiKeyHeader => req.header("api-key", key),
            },
            None => req,
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl sven_model::ModelProvider for OpenAICompatProvider {
    fn name(&self) -> &str {
        self.driver_name
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    fn supports_tool_choice_none(&self) -> bool {
        true
    }

    fn sampling_controls(&self) -> sven_model::SamplingControls {
        crate::registry_sampling(self.driver_name)
    }

    /// What the driver's own documents say of strict tool schemas and
    /// structured output (the registry), for every model it serves.
    fn model_facts(&self) -> sven_model::ModelFacts {
        sven_model::registry::get_driver(self.driver_name)
            .map_or(sven_model::ModelFacts::NOT_REPORTED, |meta| meta.facts)
    }

    fn endpoint_host(&self) -> Option<String> {
        crate::url_host(&self.chat_url)
    }

    /// Query the actual loaded context window for the configured model.
    ///
    /// Two discovery paths, tried in order:
    /// 1. `GET {server_root}/props` - llama.cpp and compatible servers expose
    ///    this with `n_ctx`, the actual KV-cache size the model was loaded
    ///    with. Only meaningful for a single-model server; there is no model
    ///    parameter, so a multi-model server has nothing correct to answer
    ///    here (see 2).
    /// 2. `GET {models_url}` (the standard `/models` list) - find the entry
    ///    whose `id` matches the configured model and read `context_length`.
    ///    Per-model, so this is the correct path for a server that hosts
    ///    several models with different capacities (e.g. brain). Real OpenAI
    ///    doesn't populate this field; hosted providers therefore still fall
    ///    through to `None` here exactly as before this path existed.
    ///
    /// Either value may be smaller than the window the list reports (e.g. the
    /// server was started with a smaller context budget than the checkpoint
    /// architecturally supports) - that's the whole point of asking the live
    /// server instead of trusting a hand-written config number.
    ///
    /// Returns `Some(n)` on success, `None` when neither path answers (hosted
    /// providers like OpenAI/Anthropic, or an unreachable/non-conforming
    /// server).
    async fn probe_context_window(&self) -> Option<u32> {
        if let Some(n) = self.probe_context_window_via_props().await {
            return Some(n);
        }
        self.probe_context_window_via_models_list().await
    }

    /// What the server itself reports serving, from `GET {models_url}`.
    async fn discover(&self) -> Option<sven_model::ServedModels> {
        let url = self.models_url.as_deref()?;
        crate::discovery::fetch_served_models(
            self.authed(self.client.get(url)),
            crate::discovery::DISCOVERY_TIMEOUT,
        )
        .await
    }

    /// List models via `GET /models` and record what the server serves
    /// (limits, modalities, prices) in the catalog cache.
    ///
    /// # Errors
    /// The server did not answer, refused the request or answered something
    /// that is not a model list. Nothing is invented in its place.
    async fn list_models(&self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        let url = self
            .models_url
            .as_deref()
            .with_context(|| format!("{} has no model list endpoint", self.driver_name))?;
        let mut req = self.authed(self.client.get(url));
        for (name, val) in &self.extra_headers {
            req = req.header(name.as_str(), val.as_str());
        }
        let body = crate::listing::get_json(req, self.driver_name).await?;
        Ok(crate::listing::record(
            self.driver_name,
            parse_models_response(&body, self.driver_name),
        ))
    }

    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        // When routing to an Anthropic or Google Gemini model via OpenRouter,
        // OpenRouter passes through content-block `cache_control` markers to
        // the underlying provider.  Using content blocks lets us separate the
        // stable system-prompt prefix (cached) from the volatile git/CI context
        // (not cached), so the provider's prompt-caching layer can activate.
        // With plain text appending, the entire system message changes every
        // turn and nothing gets cached.
        //
        // Both Anthropic and Gemini use the same `cache_control` wire format.
        // For Gemini, OpenRouter uses only the *last* breakpoint in the request;
        // the last user-message marker therefore covers the whole preceding
        // context (system + tools + conversation history).  Marking the system
        // prompt and tools as well is harmless - Gemini ignores all but the
        // last - and keeps the two code paths identical.
        let use_anthropic_cache =
            self.driver_name == "openrouter" && self.model.starts_with("anthropic/");
        let use_gemini_cache =
            self.driver_name == "openrouter" && self.model.starts_with("google/");
        let use_block_cache = use_anthropic_cache || use_gemini_cache;

        // The messages, each turn as it was filed (see `build_openai_messages_with`).
        let wire = build_openai_messages_with(&req.messages);
        let (messages, sampled) = (wire.values, wire.sampled);

        let strict_allowed = !self
            .strict_tools_refused
            .load(std::sync::atomic::Ordering::Relaxed);
        let mut tools: Vec<Value> = req
            .tools
            .iter()
            .map(|t| function_tool(t, strict_allowed))
            .collect();
        if use_block_cache {
            // Mark the last tool definition with cache_control so the full
            // tools array is cached as a stable prefix.
            if let Some(last) = tools.last_mut() {
                last["function"]["cache_control"] = json!({ "type": "ephemeral" });
            }
        }

        // OpenAI's API now uses "max_completion_tokens" for newer models (gpt-5, o1, etc.)
        // Other providers still use "max_tokens"
        let max_tokens_key = if self.driver_name == "openai" {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        // Only the estimated room left: the server bounds the reply by its
        // context exactly, which an estimate can only overshoot.
        let max_tokens = (!req.output_limit_is_room)
            .then(|| req.max_output_tokens_override.unwrap_or(self.max_tokens));

        // GPT-5 models only support temperature=1 (the default)
        // Reasoning models (o1, o3) don't support temperature parameter at all
        let use_temperature = if self.driver_name == "openai" {
            !(self.model.starts_with("o1-")
                || self.model.starts_with("o3-")
                || self.model.starts_with("gpt-5"))
        } else {
            true
        };

        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": req.stream,
            "stream_options": { "include_usage": true },
        });
        if let Some(max_tokens) = max_tokens {
            body[max_tokens_key] = json!(max_tokens);
        }
        // A per-request temperature overrides the configured one; with
        // neither the server's own default applies.
        if let Some(temperature) = crate::temperature(&req, self.temperature) {
            if use_temperature {
                body["temperature"] = json!(temperature);
            } else {
                tracing::warn!(
                    model = %self.model,
                    temperature,
                    "this model accepts no temperature; the configured one is not sent"
                );
            }
        }
        if let Some(top_p) = req.sampling.top_p {
            body["top_p"] = json!(top_p);
        }
        // `top_k` and `seed` are not in the OpenAI schema; servers ignore them.
        if let Some(top_k) = req.sampling.top_k {
            body["top_k"] = json!(top_k);
        }
        if let Some(seed) = req.sampling.seed {
            body["seed"] = json!(seed);
        }
        if req.want_logprobs {
            if self.driver_name == "brain" {
                // The training capture: the prompt and generated ids and the
                // policy's own log-probabilities, scored by the serving model
                // over the whole vocabulary.
                let mut trace = serde_json::Map::new();
                if let Some(k) = req.top_logprobs {
                    trace.insert("top_log_probs".into(), json!(k));
                }
                if let Some(n) = req.sampler_support {
                    let n =
                        sven_vocab::SamplerSupport::check_size(n).map_err(anyhow::Error::msg)?;
                    trace.insert("support".into(), json!(n));
                }
                body["policy_trace"] = if trace.is_empty() {
                    json!(true)
                } else {
                    Value::Object(trace)
                };
            } else if req.sampler_support.is_some() {
                bail!(
                    "{} cannot return the sampler's support of each generated token (--sampler-support); only a brain server's policy trace does",
                    self.driver_name
                );
            } else if req.top_logprobs.is_some() {
                // The sampler's top list is brain's policy trace; no other
                // wire carries the same quantity, and a trajectory must not
                // hold an empty field in its place.
                bail!(
                    "{} cannot return the top log-probabilities of each generated token (--top-logprobs); only a brain server's policy trace does",
                    self.driver_name
                );
            } else {
                // The OpenAI shape, with the ids the way vLLM-style servers
                // name them.
                body["logprobs"] = json!(true);
                body["return_token_ids"] = json!(true);
            }
        }
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            if req.tool_choice == sven_model::ToolChoice::None {
                body["tool_choice"] = json!("none");
            }
        }

        // Structured-output: drivers that speak the OpenAI wire format accept a
        // `response_format` field that constrains the model to valid JSON (and,
        // for `json_schema`, to a specific schema).  Callers still post-parse,
        // so this is a best-effort optimisation.  Placed before the extra_body
        // merge so users can still override it via driver_options.
        // A server that has no constrained decoding is stated to have none
        // (`ModelFacts`), and the model layer then sends no format; one that
        // refused the field once is not sent it again. The caller's
        // post-parse and retry carry the contract either way.
        let server_refuses_response_format = self
            .response_format_refused
            .load(std::sync::atomic::Ordering::Relaxed);
        if let Some(rf) = req
            .response_format
            .as_ref()
            .filter(|_| !server_refuses_response_format)
        {
            body["response_format"] = match rf {
                sven_model::ResponseFormat::JsonObject => json!({ "type": "json_object" }),
                sven_model::ResponseFormat::JsonSchema {
                    name,
                    schema,
                    strict,
                } => json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": name,
                        "schema": schema,
                        "strict": strict,
                    }
                }),
            };
        }

        // OpenRouter supports a `prompt_cache_key` body field that pins all
        // requests sharing the same key to the same cached KV prefix.  Using
        // the session ID ensures every turn within a session benefits from the
        // cached system prompt + stable conversation prefix even across
        // requests that would otherwise be treated as independent by the
        // gateway.  Other providers that speak the same field (e.g. Venice)
        // also benefit automatically.
        if self.driver_name == "openrouter" {
            if let Some(key) = &req.cache_key {
                body["prompt_cache_key"] = json!(key);
            }
        }

        // For Anthropic and Google Gemini models via OpenRouter, the system
        // message becomes a content block with `cache_control`, which
        // OpenRouter passes through to the underlying provider (Anthropic,
        // Bedrock, or Gemini), so the system prompt is cached across turns.
        //
        // Gemini note: OpenRouter uses only the *last* `cache_control` marker
        // in the request body when routing to Gemini.  Placing markers on the
        // system prompt, tools, and the last user message is still correct -
        // the last one (user message) covers everything before it, caching the
        // full system prompt + tools + conversation history in one shot.
        if use_block_cache {
            if let Some(msgs) = body["messages"].as_array_mut() {
                if let Some(first) = msgs.first_mut() {
                    if first["role"].as_str() == Some("system") {
                        let text = first["content"].as_str().unwrap_or("").to_string();
                        if !text.is_empty() {
                            first["content"] = json!([{
                                "type": "text",
                                "text": text,
                                "cache_control": { "type": "ephemeral" },
                            }]);
                        }
                    }
                }

                // Also mark the last user message with cache_control so
                // Anthropic incrementally caches the conversation history.
                // Walk backwards to find the last user message.
                for msg in msgs.iter_mut().rev() {
                    if msg["role"].as_str() == Some("user") {
                        let content = msg["content"].clone();
                        let text = match content.as_str() {
                            Some(t) => t.to_string(),
                            None => break,
                        };
                        msg["content"] = json!([{
                            "type": "text",
                            "text": text,
                            "cache_control": { "type": "ephemeral" },
                        }]);
                        break;
                    }
                }
            }
        }

        // Merge driver_options (extra_body) into the request.  Keys from the
        // user-supplied JSON object override anything sven set above, so users
        // can fine-tune provider-specific behaviour without code changes:
        //
        //   • `parse_tool_calls: false`      - disable llama.cpp grammar so
        //                                      the model can emit reasoning
        //                                      text alongside tool calls
        //   • `reasoning_format: "deepseek"` - extract <think> → reasoning_content
        //   • any other provider-specific key that sven doesn't model natively
        if let Some(map) = self.extra_body.as_object() {
            for (k, v) in map {
                body[k] = v.clone();
            }
        }

        // OpenAI's own API rejects fields outside its schema; every other server
        // (a local one, whatever the driver is called) gets the thinking controls.
        if self.driver_name != "openai" || self.local_endpoint {
            crate::thinking::apply_request_switch(&mut body, req.enable_thinking);
            crate::thinking::apply_thinking_budget(&mut body, req.thinking_budget);
        }

        debug!(
            driver = %self.driver_name,
            model = %self.model,
            tool_count = tools.len(),
            message_count = messages.len(),
            "sending completion request"
        );

        // Log full request body at trace level for debugging schema issues
        tracing::trace!(request_body = ?body, "full completion request");

        let request = |body: &Value| -> anyhow::Result<reqwest::RequestBuilder> {
            // Each reply's `sampled` record goes back as the server sent it.
            let body = &request::WithSampled {
                body,
                sampled: &sampled,
            };
            let mut http_req = if self
                .compress_requests
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                self.client
                    .post(&self.chat_url)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .header(reqwest::header::CONTENT_ENCODING, "gzip")
                    .body(crate::compression::gzip_json(body)?)
            } else {
                self.client.post(&self.chat_url).json(body)
            };
            http_req = crate::trace_headers::traced(self.authed(http_req), req.trace.as_ref());
            for (name, val) in &self.extra_headers {
                http_req = http_req.header(name.as_str(), val.as_str());
            }
            // For Anthropic models via OpenRouter, opt in to the prompt-caching
            // beta so that the cache_control markers we added above are honoured.
            // Gemini does not require this header; the markers are always active.
            if use_anthropic_cache {
                http_req = http_req.header("anthropic-beta", "prompt-caching-2024-07-31");
            }
            Ok(http_req)
        };
        let mut resp = request(&body)?
            .send()
            .await
            .with_context(|| format!("{} request failed", self.driver_name))?;
        // A server that takes no encoded body says so (415): ask it again
        // plainly, and plainly from then on.
        if resp.status() == reqwest::StatusCode::UNSUPPORTED_MEDIA_TYPE
            && self
                .compress_requests
                .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            self.compression_offered
                .store(false, std::sync::atomic::Ordering::Relaxed);
            resp = request(&body)?
                .send()
                .await
                .with_context(|| format!("{} request failed", self.driver_name))?;
        }
        self.learn_encodings(resp.headers());

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            // A server that does not take an optional constraint refuses it
            // with a 400 that names it: ask once more without it, and
            // remember. `response_format` goes first; `strict` on the tools
            // is what is left out when only that is named.
            let bad_request = status == reqwest::StatusCode::BAD_REQUEST;
            let refused_format = bad_request
                && text.contains("response_format")
                && body.get("response_format").is_some();
            let refused_strict = bad_request
                && !refused_format
                && text.contains("strict")
                && body["tools"].as_array().is_some_and(|tools| {
                    tools.iter().any(|t| t["function"].get("strict").is_some())
                });
            if !refused_format && !refused_strict {
                bail!(
                    "{} error {status}: {}",
                    self.driver_name,
                    crate::server_text::printable(&text)
                );
            }
            if refused_format {
                self.response_format_refused
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                if let Some(fields) = body.as_object_mut() {
                    fields.remove("response_format");
                }
            } else {
                self.strict_tools_refused
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                for tool in body["tools"].as_array_mut().into_iter().flatten() {
                    if let Some(function) = tool["function"].as_object_mut() {
                        function.remove("strict");
                    }
                }
            }
            resp = request(&body)?
                .send()
                .await
                .with_context(|| format!("{} request failed", self.driver_name))?;
            if !resp.status().is_success() {
                let status = resp.status();
                let text = resp.text().await.unwrap_or_default();
                bail!(
                    "{} error {status}: {}",
                    self.driver_name,
                    crate::server_text::printable(&text)
                );
            }
        }

        // A server answers a request that did not ask to stream (and some
        // answer any request) with one JSON object; the content type says
        // which, not the request.
        let whole = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim_start().starts_with("application/json"));
        if whole {
            let body = resp
                .text()
                .await
                .with_context(|| format!("{} answer could not be read", self.driver_name))?;
            let events = decode_whole(&body, req.sampling.seed);
            return Ok(Box::pin(futures::stream::iter(events)));
        }

        // SSE events can be split across TCP packets, and a body that ends
        // before the generation did is an error, not a short answer; both
        // are the decoder's job (see `stream::SseDecoder`).
        let event_stream = decode_events(resp.bytes_stream(), req.sampling.seed);

        Ok(Box::pin(event_stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_model::ModelProvider;

    fn make_provider() -> OpenAICompatProvider {
        OpenAICompatProvider::new(
            "test-compat",
            "test-model".into(),
            None,
            "http://localhost:9999/v1",
            Some(1024),
            Some(0.0),
            vec![],
            AuthStyle::Bearer,
            serde_json::Value::Null,
        )
    }

    fn config(provider: &str, options: serde_json::Value) -> ModelConfig {
        ModelConfig {
            provider: provider.into(),
            name: "m".into(),
            driver_options: options,
            ..ModelConfig::default()
        }
    }

    #[test]
    fn a_gateways_headers_and_option_rewrites_come_from_its_registry_entry() {
        let driver = |id| sven_model::get_driver(id).unwrap();
        let openrouter = OpenAICompatProvider::for_driver(
            driver("openrouter"),
            &config("openrouter", json!({"auto_router_allowed_models": ["a/*"]})),
            Some("k".into()),
            "http://localhost:9999/v1",
            None,
        );
        assert!(openrouter
            .extra_headers
            .contains(&("X-Title".into(), "sven".into())));
        assert_eq!(
            openrouter.extra_body["plugins"][0]["allowed_models"],
            json!(["a/*"])
        );

        let portkey = OpenAICompatProvider::for_driver(
            driver("portkey"),
            &config("portkey", json!({"portkey_virtual_key": "pk"})),
            Some("k".into()),
            "http://localhost:9999/v1",
            None,
        );
        assert_eq!(
            portkey.extra_headers,
            [("x-portkey-virtual-key".to_string(), "pk".to_string())]
        );

        let groq = OpenAICompatProvider::for_driver(
            driver("groq"),
            &config("groq", serde_json::Value::Null),
            None,
            "http://localhost:9999/v1",
            None,
        );
        assert!(groq.extra_headers.is_empty());
        assert_eq!(groq.name(), "groq");
    }

    #[test]
    fn name_returns_driver_name() {
        let p = make_provider();
        assert_eq!(p.name(), "test-compat");
    }

    #[test]
    fn model_name_returns_model() {
        let p = make_provider();
        assert_eq!(p.model_name(), "test-model");
    }

    #[test]
    fn chat_url_appends_path() {
        let p = make_provider();
        assert_eq!(p.chat_url, "http://localhost:9999/v1/chat/completions");
    }

    #[test]
    fn base_url_trailing_slash_stripped() {
        let p = OpenAICompatProvider::new(
            "x",
            "m".into(),
            None,
            "http://localhost:1234/v1/",
            None,
            None,
            vec![],
            AuthStyle::Bearer,
            serde_json::Value::Null,
        );
        assert_eq!(p.chat_url, "http://localhost:1234/v1/chat/completions");
    }

    #[test]
    fn extra_headers_stored() {
        let p = OpenAICompatProvider::new(
            "openrouter",
            "m".into(),
            None,
            "https://openrouter.ai/api/v1",
            None,
            None,
            vec![("HTTP-Referer".into(), "https://example.com".into())],
            AuthStyle::Bearer,
            serde_json::Value::Null,
        );
        assert_eq!(p.extra_headers.len(), 1);
        assert_eq!(p.extra_headers[0].0, "HTTP-Referer");
    }

    #[test]
    fn a_model_call_names_the_conversation_it_is_made_for_and_only_then() {
        let driver = sven_model::registry::get_driver("openai").expect("the openai driver");
        let mut cfg = crate::ModelConfig {
            provider: "openai".into(),
            name: "m".into(),
            ..crate::ModelConfig::default()
        };
        let plain = OpenAICompatProvider::for_driver(driver, &cfg, None, "https://s/v1", None);
        assert!(plain
            .extra_headers
            .iter()
            .all(|(name, _)| name != crate::config::SESSION_HEADER));
        cfg.session = Some("conv-1".into());
        let named = OpenAICompatProvider::for_driver(driver, &cfg, None, "https://s/v1", None);
        assert!(named
            .extra_headers
            .contains(&(crate::config::SESSION_HEADER.into(), "conv-1".into())));
        // Never in the body the model reads.
        assert!(named.extra_body.get("session").is_none());
    }

    // ── extra_body (driver_options) ───────────────────────────────────────────

    /// Verify that keys in extra_body are merged into the request JSON.
    #[test]
    fn extra_body_keys_are_merged_into_request() {
        use serde_json::json;

        let extra = json!({ "parse_tool_calls": false, "reasoning_format": "deepseek" });
        let p = OpenAICompatProvider::new(
            "llama",
            "qwen2.5".into(),
            None,
            "http://localhost:8080/v1",
            None,
            None,
            vec![],
            AuthStyle::Bearer,
            extra,
        );

        // Simulate what complete() does: build a base body and merge extra_body.
        let mut body = json!({
            "model": p.model,
            "stream": true,
            "max_tokens": p.max_tokens,
        });
        if let Some(map) = p.extra_body.as_object() {
            for (k, v) in map {
                body[k] = v.clone();
            }
        }

        assert_eq!(body["parse_tool_calls"], json!(false));
        assert_eq!(body["reasoning_format"], json!("deepseek"));
        assert_eq!(body["model"], json!("qwen2.5"));
    }

    /// Verify that Null extra_body does not alter the request JSON.
    #[test]
    fn null_extra_body_does_not_alter_request() {
        use serde_json::json;

        let p = make_provider();
        let mut body = json!({ "model": p.model, "stream": true });
        if let Some(map) = p.extra_body.as_object() {
            for (k, v) in map {
                body[k] = v.clone();
            }
        }

        let obj = body.as_object().unwrap();
        assert_eq!(obj.len(), 2, "no extra keys should be inserted");
    }

    /// Verify that extra_body keys override sven-computed keys (user wins).
    #[test]
    fn extra_body_overrides_computed_keys() {
        use serde_json::json;

        let extra = json!({ "stream": false, "temperature": 0.9 });
        let p = OpenAICompatProvider::new(
            "test",
            "m".into(),
            None,
            "http://localhost/v1",
            None,
            Some(0.2),
            vec![],
            AuthStyle::Bearer,
            extra,
        );

        let mut body = json!({ "stream": true, "temperature": p.temperature });
        if let Some(map) = p.extra_body.as_object() {
            for (k, v) in map {
                body[k] = v.clone();
            }
        }

        assert_eq!(
            body["stream"],
            json!(false),
            "extra_body should override stream"
        );
        assert_eq!(
            body["temperature"],
            json!(0.9),
            "extra_body should override temperature"
        );
    }

    // ── parse_sse_chunk ───────────────────────────────────────────────────────

    #[test]
    fn parse_sse_text_delta() {
        let v = serde_json::json!({
            "choices": [{ "delta": { "content": "hello" } }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t == "hello"));
    }

    #[test]
    fn parse_sse_empty_content_is_empty_text_delta() {
        let v = serde_json::json!({
            "choices": [{ "delta": { "content": "" } }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t.is_empty()));
    }

    #[test]
    fn parse_sse_no_content_no_tools_is_empty_text_delta() {
        let v = serde_json::json!({
            "choices": [{ "delta": {} }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t.is_empty()));
    }

    #[test]
    fn parse_sse_error_frame_is_hard_failure() {
        // Reproduces brain's actual on-the-wire behaviour: HTTP 200 + SSE
        // headers are already committed, then the server discovers the
        // request can't be served and emits `{"error": {...}}` in place of
        // a `choices` delta.  Without this check the frame falls through to
        // the catch-all empty TextDelta and the caller sees a "successful"
        // empty completion instead of the failure the server reported.
        let v = serde_json::json!({
            "error": {
                "code": "invalid_request",
                "message": "the model failed to process the request",
                "type": "invalid_request_error"
            }
        });
        let err = parse_sse_chunk(&v).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("invalid_request"), "unexpected message: {msg}");
        // Said as a refusal: the same request is refused again, so a caller
        // that retries what may pass does not retry this.
        assert!(msg.starts_with("request refused"), "{msg}");
        assert!(
            msg.contains("the model failed to process the request"),
            "unexpected message: {msg}"
        );
    }

    #[test]
    fn parse_sse_error_frame_without_code_still_fails() {
        let v = serde_json::json!({ "error": { "message": "boom" } });
        let err = parse_sse_chunk(&v).unwrap_err();
        assert!(err.to_string().contains("boom"));
    }

    #[test]
    fn a_refusal_in_a_stream_is_told_from_a_failure() {
        let said = |error: serde_json::Value| {
            parse_sse_chunk(&serde_json::json!({ "error": error }))
                .unwrap_err()
                .to_string()
        };
        for kind in [
            "invalid_request_error",
            "authentication_error",
            "permission_error",
            "insufficient_quota",
        ] {
            let refused = said(serde_json::json!({ "type": kind, "message": "no" }));
            assert_eq!(refused, format!("request refused ({kind}): no"));
        }
        // What may pass, or says nothing of its kind, is the server's failure.
        for error in [
            serde_json::json!({ "type": "server_error", "message": "no" }),
            serde_json::json!({ "type": "rate_limit_error", "message": "no" }),
            serde_json::json!({ "code": 502, "message": "no" }),
        ] {
            assert!(said(error).starts_with("server error"));
        }
    }

    #[test]
    fn parse_sse_null_error_falls_through() {
        // `"error": null` is not an error frame - some providers include the
        // key unconditionally. Must fall through to normal delta parsing.
        let v = serde_json::json!({
            "error": null,
            "choices": [{ "delta": { "content": "hi" } }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t == "hi"));
    }

    #[test]
    fn parse_sse_frame_with_no_choices_and_no_known_shape_is_hard_failure() {
        // Not usage, not timings, not error, not choices - an unrecognised
        // shape must never silently degrade to an empty "success".
        let v = serde_json::json!({ "id": "chatcmpl-x", "object": "chat.completion.chunk" });
        assert!(parse_sse_chunk(&v).is_err());
    }

    #[test]
    fn parse_sse_finish_reason_content_filter_is_hard_failure() {
        let v = serde_json::json!({
            "choices": [{ "finish_reason": "content_filter", "delta": {} }]
        });
        assert!(parse_sse_chunk(&v).is_err());
    }

    #[test]
    fn parse_sse_finish_reason_error_is_hard_failure() {
        let v = serde_json::json!({
            "choices": [{ "finish_reason": "error", "delta": {} }]
        });
        assert!(parse_sse_chunk(&v).is_err());
    }

    #[test]
    fn parse_sse_finish_reason_length_is_max_tokens() {
        let v = serde_json::json!({
            "choices": [{ "finish_reason": "length", "delta": {} }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::MaxTokens));
    }

    #[test]
    fn parse_sse_finish_reason_stop_falls_through_to_delta() {
        // "stop" is the normal, successful terminal reason - must not error.
        let v = serde_json::json!({
            "choices": [{ "finish_reason": "stop", "delta": { "content": "" } }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t.is_empty()));
    }

    #[test]
    fn parse_sse_tool_call_start_with_id_and_name() {
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": "call_abc",
                        "function": { "name": "shell", "arguments": "" }
                    }]
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ToolCall { index, id, name, arguments }
                if *index == 0 && id == "call_abc" && name == "shell" && arguments.is_empty()),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_tool_call_nonzero_index() {
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "index": 2,
                        "id": "call_xyz",
                        "function": { "name": "read_file", "arguments": "" }
                    }]
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ToolCall { index, id, .. }
                if *index == 2 && id == "call_xyz"),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_tool_call_args_delta() {
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "tool_calls": [{
                        "id": "",
                        "function": { "name": "", "arguments": "{\"cmd\": " }
                    }]
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ToolCall { arguments, .. } if arguments == "{\"cmd\": "),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_usage_event() {
        let v = serde_json::json!({
            "usage": { "prompt_tokens": 100, "completion_tokens": 50 }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(
                ev,
                ResponseEvent::Usage {
                    input_tokens: 100,
                    output_tokens: 50,
                    ..
                }
            ),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_usage_event_with_cached_tokens() {
        let v = serde_json::json!({
            "usage": {
                "prompt_tokens": 200,
                "completion_tokens": 40,
                "prompt_tokens_details": { "cached_tokens": 150 }
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        // input_tokens must be fresh-only (200 total − 150 cached = 50).
        assert!(
            matches!(
                ev,
                ResponseEvent::Usage {
                    input_tokens: 50,
                    output_tokens: 40,
                    cache_read_tokens: 150,
                    ..
                }
            ),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_usage_event_with_cache_write_tokens() {
        // OpenRouter reports both cache reads and cache writes in
        // prompt_tokens_details (non-zero cache_write_tokens on the first turn
        // when Anthropic / Gemini cache entries are being written).
        let v = serde_json::json!({
            "usage": {
                "prompt_tokens": 5000,
                "completion_tokens": 80,
                "prompt_tokens_details": {
                    "cached_tokens": 0,
                    "cache_write_tokens": 4800,
                }
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        // input_tokens must be fresh-only (5000 total − 0 cache_read − 4800 cache_write = 200).
        assert!(
            matches!(
                ev,
                ResponseEvent::Usage {
                    input_tokens: 200,
                    output_tokens: 80,
                    cache_read_tokens: 0,
                    cache_write_tokens: 4800,
                    cost_usd: None,
                }
            ),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_null_usage_falls_through_to_delta() {
        // When usage is null (not the final stats chunk), it should fall
        // through to delta parsing rather than emit a Usage event.
        let v = serde_json::json!({
            "usage": null,
            "choices": [{ "delta": { "content": "hi" } }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(matches!(ev, ResponseEvent::TextDelta(t) if t == "hi"));
    }

    // ── Multimodal message serialization ────────────────────────────────────────

    #[test]
    fn plain_text_message_serialized_as_string_content() {
        use sven_model::Message;
        let msgs = vec![Message::user("hello world")];
        let json = build_openai_messages(&msgs);
        assert_eq!(json[0]["role"], "user");
        assert_eq!(json[0]["content"], "hello world");
    }

    #[test]
    fn content_parts_single_text_collapses_to_string() {
        // user_with_parts(single text) collapses to MessageContent::Text for
        // cleaner serialization - the wire format should be a plain string.
        use sven_model::{ContentPart, Message};
        let msg = Message::user_with_parts(vec![ContentPart::Text {
            text: "describe this".into(),
        }]);
        let json = build_openai_messages(&[msg]);
        assert_eq!(json[0]["content"], "describe this");
    }

    #[test]
    fn content_parts_with_image_serialized_as_image_url_block() {
        use sven_model::{ContentPart, Message};
        let data_url = "data:image/png;base64,iVBORw0KGgo=";
        let msg = Message::user_with_parts(vec![
            ContentPart::Text {
                text: "what is this?".into(),
            },
            ContentPart::image(data_url),
        ]);
        let json = build_openai_messages(&[msg]);
        let content = &json[0]["content"];
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], data_url);
    }

    /// The OpenAI wire takes only text in a `tool` message: DeepInfra,
    /// SiliconFlow and Novita refuse an array there ("Input should be a
    /// valid string"). An image a tool returned goes in one user message
    /// after the turn's tool results, naming the call it came from.
    #[test]
    fn a_tool_results_image_follows_the_tool_messages_as_a_user_message() {
        use sven_model::{FunctionCall, Message, MessageContent, Role, ToolContentPart};
        let data_url = "data:image/jpeg;base64,/9j/4AAQ=";
        let call = |id: &str| Message {
            role: Role::Assistant,
            content: MessageContent::ToolCall {
                tool_call_id: id.into(),
                function: FunctionCall {
                    name: "read_file".into(),
                    arguments: "{}".into(),
                },
            },
            reasoning: None,
            sampled: None,
        };
        let messages = [
            call("tc-1"),
            call("tc-99"),
            Message::tool_result("tc-1", "plain"),
            Message::tool_result_with_parts(
                "tc-99",
                vec![
                    ToolContentPart::Text {
                        text: "image captured".into(),
                    },
                    ToolContentPart::Image {
                        image_url: data_url.into(),
                    },
                ],
            ),
        ];
        let json = build_openai_messages(&messages);
        assert_eq!(json.len(), 4, "{json:#?}");
        assert_eq!(
            (&json[1]["role"], &json[1]["content"]),
            (&json!("tool"), &json!("plain"))
        );
        assert_eq!(json[2]["role"], "tool");
        assert_eq!(
            json[2]["content"], "image captured",
            "a tool message carries text only"
        );
        assert_eq!(json[3]["role"], "user");
        let parts = json[3]["content"].as_array().unwrap();
        assert!(parts[0]["text"].as_str().unwrap().contains("tc-99"));
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(parts[1]["image_url"]["url"], data_url);
    }

    #[test]
    fn tool_result_plain_text_serialized_as_string() {
        use sven_model::Message;
        let msg = Message::tool_result("tc-1", "just text");
        let json = build_openai_messages(&[msg]);
        assert_eq!(json[0]["content"], "just text");
    }

    #[test]
    fn image_with_detail_low_includes_detail_field() {
        use sven_model::{ContentPart, Message};
        let url = "data:image/png;base64,iVBORw0KGgo=";
        let msg = Message::user_with_parts(vec![
            ContentPart::Text {
                text: "what logo is this?".into(),
            },
            ContentPart::image_with_detail(url, "low"),
        ]);
        let json = build_openai_messages(&[msg]);
        let content = &json[0]["content"];
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], url);
        assert_eq!(content[1]["image_url"]["detail"], "low");
    }

    #[test]
    fn image_without_detail_omits_detail_field() {
        use sven_model::{ContentPart, Message};
        let url = "data:image/png;base64,iVBORw0KGgo=";
        let msg = Message::user_with_parts(vec![
            ContentPart::Text {
                text: "describe".into(),
            },
            ContentPart::image(url),
        ]);
        let json = build_openai_messages(&[msg]);
        let content = &json[0]["content"];
        assert_eq!(content[1]["type"], "image_url");
        // detail should be absent when None
        assert!(content[1]["image_url"]["detail"].is_null());
    }

    // ── SSE line-buffer regression tests ─────────────────────────────────────
    //
    // Root cause: the old `flat_map` processed each TCP byte chunk independently
    // with `str::lines()`.  When an SSE event was split across two TCP packets
    // the first half (no `\n`) was silently dropped because it couldn't be
    // parsed as complete JSON, and the second half was dropped because it had
    // no `data: ` prefix.  For parallel tool calls (many index values) this
    // caused:
    //   • `id` and `name` to be empty (those chunks were dropped)
    //   • argument fragments to fall into slot 0 via `unwrap_or(0)`
    //   • corrupted JSON argument strings in the session history
    //   • OpenAI 400 "empty string" error on the next round
    //
    // The fix: `drain_complete_sse_lines` maintains a persistent buffer across
    // chunks; only complete `\n`-terminated lines are parsed.

    #[test]
    fn drain_complete_lines_handles_single_complete_line() {
        let line = r#"{"choices":[{"delta":{"content":"hi"}}]}"#;
        let mut buf = format!("data: {line}\n");
        let events = drain_complete_sse_lines(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t == "hi"));
        assert!(buf.is_empty(), "buffer should be drained");
    }

    #[test]
    fn drain_complete_lines_retains_incomplete_last_line() {
        let partial = "data: {\"choices\":[{\"delta\":{\"content\":\"hel";
        let mut buf = partial.to_string();
        let events = drain_complete_sse_lines(&mut buf);
        assert!(events.is_empty(), "no complete line yet");
        assert_eq!(buf, partial, "partial line must stay in buffer");
    }

    #[test]
    fn sse_event_split_across_two_chunks_is_parsed_correctly() {
        // Simulate an SSE event for a tool call where the JSON is delivered
        // in two TCP packets.  The old code would drop BOTH halves silently.
        let full_line = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"shell","arguments":""}}]}}]}"#;
        let split = full_line.len() / 2;
        let chunk1 = &full_line[..split];
        let chunk2 = &full_line[split..];

        let mut buf = String::new();

        // First chunk: no newline yet - no events emitted
        buf.push_str(chunk1);
        let events1 = drain_complete_sse_lines(&mut buf);
        assert!(events1.is_empty(), "should not emit partial event");
        assert!(!buf.is_empty(), "buffer must hold partial line");

        // Second chunk + newline: completes the event
        buf.push_str(chunk2);
        buf.push('\n');
        let events2 = drain_complete_sse_lines(&mut buf);
        assert_eq!(events2.len(), 1, "should emit exactly one event");
        assert!(buf.is_empty());

        match &events2[0] {
            Ok(ResponseEvent::ToolCall {
                index, id, name, ..
            }) => {
                assert_eq!(*index, 0, "index should be 0");
                assert_eq!(id, "call_1", "id should be preserved");
                assert_eq!(name, "shell", "name should be preserved");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn multiple_sse_events_in_one_tcp_chunk_all_parsed() {
        // Two complete SSE events in a single TCP packet.
        let chunk = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c0\",\"function\":{\"name\":\"glob\",\"arguments\":\"\"}}]}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"c1\",\"function\":{\"name\":\"grep\",\"arguments\":\"\"}}]}}]}\n",
        );
        let mut buf = chunk.to_string();
        let events = drain_complete_sse_lines(&mut buf);
        assert_eq!(events.len(), 2, "both events should be parsed");
        assert!(buf.is_empty());

        match &events[0] {
            Ok(ResponseEvent::ToolCall {
                index, id, name, ..
            }) => {
                assert_eq!(*index, 0);
                assert_eq!(id, "c0");
                assert_eq!(name, "glob");
            }
            other => panic!("unexpected first event: {other:?}"),
        }
        match &events[1] {
            Ok(ResponseEvent::ToolCall {
                index, id, name, ..
            }) => {
                assert_eq!(*index, 1);
                assert_eq!(id, "c1");
                assert_eq!(name, "grep");
            }
            other => panic!("unexpected second event: {other:?}"),
        }
    }

    #[test]
    fn argument_chunk_split_does_not_corrupt_args() {
        // Simulate a tool call where the arguments are streamed in pieces and
        // the SSE line containing one argument fragment is split across two
        // TCP chunks.  The accumulated args_buf must contain only the correct
        // arguments for the right tool call.
        let args_line = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"pattern\":"}}]}}]}"#;
        let split = 60; // split inside the JSON arguments string
        let chunk1 = &args_line[..split];
        let chunk2 = &args_line[split..];

        let mut buf = String::new();
        buf.push_str(chunk1);
        let e1 = drain_complete_sse_lines(&mut buf);
        assert!(e1.is_empty());

        buf.push_str(chunk2);
        buf.push('\n');
        let e2 = drain_complete_sse_lines(&mut buf);
        assert_eq!(e2.len(), 1);

        match &e2[0] {
            Ok(ResponseEvent::ToolCall {
                index, arguments, ..
            }) => {
                assert_eq!(*index, 0);
                assert_eq!(
                    arguments, r#"{"pattern":"#,
                    "args should be the complete fragment, not mixed"
                );
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn done_event_is_parsed_correctly() {
        let mut buf = "data: [DONE]\n".to_string();
        let events = drain_complete_sse_lines(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], Ok(ResponseEvent::Done)));
    }

    #[test]
    fn windows_crlf_line_endings_are_handled() {
        let line = r#"{"choices":[{"delta":{"content":"hi"}}]}"#;
        let mut buf = format!("data: {line}\r\n");
        let events = drain_complete_sse_lines(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t == "hi"));
    }

    // ── Parallel tool call coalescing ────────────────────────────────────────

    /// The API's assistant message holds the turn's `content` and its
    /// `tool_calls` together; sending the text as a message of its own makes
    /// a turn that ended before its calls.
    #[test]
    fn a_turns_text_travels_with_its_tool_calls() {
        use sven_model::{FunctionCall, Message, MessageContent, Role};
        let msgs = vec![
            Message::assistant("Let me look:"),
            Message {
                role: Role::Assistant,
                content: MessageContent::ToolCall {
                    tool_call_id: "call_1".into(),
                    function: FunctionCall {
                        name: "read_file".into(),
                        arguments: "{}".into(),
                    },
                },
                reasoning: None,
                sampled: None,
            },
            Message::tool_result("call_1", "x"),
        ];
        let out = build_openai_messages(&msgs);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0]["content"], "Let me look:");
        assert_eq!(out[0]["tool_calls"][0]["id"], "call_1");
    }

    #[test]
    fn two_consecutive_tool_call_messages_coalesced_into_one_assistant_message() {
        use sven_model::{FunctionCall, Message, MessageContent, Role};
        let msgs = vec![
            Message {
                role: Role::Assistant,
                content: MessageContent::ToolCall {
                    tool_call_id: "call_1".into(),
                    function: FunctionCall {
                        name: "glob".into(),
                        arguments: r#"{"pattern":"*.c"}"#.into(),
                    },
                },
                reasoning: None,
                sampled: None,
            },
            Message {
                role: Role::Assistant,
                content: MessageContent::ToolCall {
                    tool_call_id: "call_2".into(),
                    function: FunctionCall {
                        name: "read_file".into(),
                        arguments: r#"{"path":"main.c"}"#.into(),
                    },
                },
                reasoning: None,
                sampled: None,
            },
            Message::tool_result("call_1", "found 3 files"),
            Message::tool_result("call_2", "int main() {}"),
        ];
        let json = build_openai_messages(&msgs);
        // Two tool calls → one assistant message + two tool messages = 3 total
        assert_eq!(
            json.len(),
            3,
            "expected 3 wire messages, got {}",
            json.len()
        );
        assert_eq!(json[0]["role"], "assistant");
        let calls = json[0]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0]["id"], "call_1");
        assert_eq!(calls[1]["id"], "call_2");
        assert_eq!(json[1]["role"], "tool");
        assert_eq!(json[1]["tool_call_id"], "call_1");
        assert_eq!(json[2]["role"], "tool");
        assert_eq!(json[2]["tool_call_id"], "call_2");
    }

    // ── DeepSeek cache hit token parsing ────────────────────────────────────

    #[test]
    fn parse_sse_deepseek_cache_hit_tokens_at_root() {
        // DeepSeek V3 puts cache metrics directly on the usage object, not
        // nested inside prompt_tokens_details.
        let v = serde_json::json!({
            "usage": {
                "prompt_tokens": 500,
                "completion_tokens": 30,
                "prompt_cache_hit_tokens": 400,
                "prompt_cache_miss_tokens": 100,
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        // input_tokens must be fresh-only (500 total − 400 cached = 100).
        assert!(
            matches!(
                ev,
                ResponseEvent::Usage {
                    input_tokens: 100,
                    output_tokens: 30,
                    cache_read_tokens: 400,
                    ..
                }
            ),
            "unexpected event: {ev:?}"
        );
    }

    #[test]
    fn parse_sse_openai_format_takes_priority_over_deepseek_fallback() {
        // When both formats are present (hypothetical), the OpenAI nested
        // format takes priority (first branch of .or_else chain wins).
        let v = serde_json::json!({
            "usage": {
                "prompt_tokens": 300,
                "completion_tokens": 20,
                "prompt_tokens_details": { "cached_tokens": 250 },
                "prompt_cache_hit_tokens": 999,
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(
                ev,
                ResponseEvent::Usage {
                    cache_read_tokens: 250, // OpenAI nested value wins
                    ..
                }
            ),
            "unexpected event: {ev:?}"
        );
    }

    // ── Single tool call ─────────────────────────────────────────────────────

    #[test]
    fn single_tool_call_message_still_works() {
        use sven_model::{FunctionCall, Message, MessageContent, Role};
        let msgs = vec![
            Message {
                role: Role::Assistant,
                content: MessageContent::ToolCall {
                    tool_call_id: "call_1".into(),
                    function: FunctionCall {
                        name: "shell".into(),
                        arguments: r#"{"command":"ls"}"#.into(),
                    },
                },
                reasoning: None,
                sampled: None,
            },
            Message::tool_result("call_1", "file.txt"),
        ];
        let json = build_openai_messages(&msgs);
        assert_eq!(json.len(), 2);
        assert_eq!(json[0]["role"], "assistant");
        let calls = json[0]["tool_calls"].as_array().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["id"], "call_1");
    }

    // ── reasoning_content (llama.cpp / Qwen3 thinking) ───────────────────────

    #[test]
    fn reasoning_content_produces_thinking_delta() {
        // llama.cpp emits thinking via `reasoning_content` on the delta.
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "content": "",
                    "reasoning_content": "Let me think about this..."
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ThinkingDelta(t) if t == "Let me think about this..."),
            "expected ThinkingDelta, got {ev:?}"
        );
    }

    #[test]
    fn reasoning_content_empty_string_falls_through_to_text_delta() {
        // When reasoning_content is present but empty, we should fall through
        // to the text content (e.g. the transition chunk when thinking ends).
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "content": "The answer is 42.",
                    "reasoning_content": ""
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::TextDelta(t) if t == "The answer is 42."),
            "expected TextDelta after empty reasoning_content, got {ev:?}"
        );
    }

    #[test]
    fn reasoning_content_null_falls_through_to_text_delta() {
        // Some providers send `"reasoning_content": null` when not thinking.
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "content": "hello",
                    "reasoning_content": null
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::TextDelta(t) if t == "hello"),
            "expected TextDelta when reasoning_content is null, got {ev:?}"
        );
    }

    #[test]
    fn reasoning_content_only_no_text_content() {
        // Pure thinking chunk - no content field at all.
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "reasoning_content": "Step 1: analyse the problem."
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ThinkingDelta(t) if t == "Step 1: analyse the problem."),
            "expected ThinkingDelta, got {ev:?}"
        );
    }

    #[test]
    fn reasoning_content_sse_round_trip_through_line_buffer() {
        // Verify that a split SSE line carrying reasoning_content is handled
        // the same way as a split text-delta line (the buffer reassembles it).
        let full_line = r#"data: {"choices":[{"delta":{"reasoning_content":"thinking..."}}]}"#;
        let split = full_line.len() / 2;
        let chunk1 = &full_line[..split];
        let chunk2 = &full_line[split..];

        let mut buf = String::new();
        buf.push_str(chunk1);
        let e1 = drain_complete_sse_lines(&mut buf);
        assert!(e1.is_empty(), "should not emit partial event");

        buf.push_str(chunk2);
        buf.push('\n');
        let e2 = drain_complete_sse_lines(&mut buf);
        assert_eq!(e2.len(), 1);
        assert!(
            matches!(&e2[0], Ok(ResponseEvent::ThinkingDelta(t)) if t == "thinking..."),
            "unexpected event: {:?}",
            e2[0]
        );
    }

    // ── llama.cpp timings ─────────────────────────────────────────────────────
    // llama.cpp emits performance metrics in a top-level `timings` object in
    // the final SSE chunk.  We parse this into a Usage event.

    #[test]
    fn llama_cpp_timings_produces_usage_event() {
        let v = serde_json::json!({
            "choices": [{"finish_reason": "stop", "index": 0, "delta": {}}],
            "timings": {
                "cache_n": 40,
                "prompt_n": 1,
                "prompt_ms": 109.438,
                "predicted_n": 60,
                "predicted_ms": 5783.6,
                "predicted_per_token_ms": 96.39,
                "predicted_per_second": 10.37
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(
                &ev,
                ResponseEvent::Usage {
                    input_tokens: 1,       // prompt_n (fresh only)
                    output_tokens: 60,     // predicted_n
                    cache_read_tokens: 40, // cache_n
                    ..
                }
            ),
            "expected Usage from llama.cpp timings, got {ev:?}"
        );
    }

    #[test]
    fn llama_cpp_timings_with_no_cache_hits() {
        let v = serde_json::json!({
            "choices": [{"finish_reason": "stop", "index": 0, "delta": {}}],
            "timings": {
                "cache_n": 0,
                "prompt_n": 50,
                "predicted_n": 30
            }
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(
                &ev,
                ResponseEvent::Usage {
                    input_tokens: 50,
                    output_tokens: 30,
                    cache_read_tokens: 0,
                    ..
                }
            ),
            "expected Usage with no cache hits, got {ev:?}"
        );
    }

    // ── OpenRouter `reasoning` field ─────────────────────────────────────────
    // OpenRouter aggregator exposes reasoning via a `reasoning` field on the
    // delta (different name from llama.cpp's `reasoning_content`).

    #[test]
    fn openrouter_reasoning_field_produces_thinking_delta() {
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "content": "",
                    "reasoning": "I should consider both sides."
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ThinkingDelta(t) if t == "I should consider both sides."),
            "expected ThinkingDelta from OpenRouter reasoning field, got {ev:?}"
        );
    }

    // ── Unicode across chunk boundary ─────────────────────────────────────────
    // Before the Vec<u8> fix, calling String::from_utf8_lossy on each raw TCP
    // chunk independently would replace the stranded lead byte (e.g. 0xC3) and
    // the stranded continuation byte (0xA9) each with U+FFFD, so 'é' became
    // "??".  After the fix the bytes are buffered and decoded as a unit.

    /// Helper: build a single-choice text-delta SSE line with the given content,
    /// convert to bytes, split at `split_pos`, feed both chunks through
    /// `drain_complete_sse_lines_bytes`, and assert the extracted TextDelta
    /// matches `expected`.
    fn assert_unicode_survives_split(content: &str, split_pos: usize) {
        let json_line = format!(r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}"#);
        let raw: Vec<u8> = format!("{json_line}\n").into_bytes();
        assert!(
            split_pos < raw.len(),
            "split_pos {split_pos} out of range (len={})",
            raw.len()
        );

        let mut buf: Vec<u8> = Vec::new();

        buf.extend_from_slice(&raw[..split_pos]);
        let events1 = drain_complete_sse_lines_bytes(&mut buf);
        assert!(
            events1.is_empty(),
            "no complete line after first chunk (split={split_pos})"
        );

        buf.extend_from_slice(&raw[split_pos..]);
        let events2 = drain_complete_sse_lines_bytes(&mut buf);
        assert_eq!(events2.len(), 1, "should emit exactly one event");
        assert!(
            matches!(&events2[0], Ok(ResponseEvent::TextDelta(t)) if t == content),
            "split at byte {split_pos}: expected TextDelta({content:?}), got {:?}",
            events2[0]
        );
    }

    #[test]
    fn unicode_split_across_chunk_boundary_is_preserved() {
        // 'é' = U+00E9 → UTF-8: [0xC3, 0xA9].  Split so 0xC3 is in chunk 1.
        let content = "caf\u{00e9}";
        let raw: Vec<u8> = format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}{}"#,
            "\n"
        )
        .into_bytes();
        let split_pos = raw.iter().position(|&b| b == 0xC3).expect("é not found");
        assert_unicode_survives_split(content, split_pos);
    }

    #[test]
    fn three_byte_utf8_split_after_byte_1() {
        // '中' = U+4E2D → UTF-8: [0xE4, 0xB8, 0xAD].  Split after the lead byte.
        let content = "\u{4e2d}\u{6587}"; // 中文
        let raw: Vec<u8> = format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}{}"#,
            "\n"
        )
        .into_bytes();
        let split_pos = raw.iter().position(|&b| b == 0xE4).expect("中 not found");
        assert_unicode_survives_split(content, split_pos);
    }

    #[test]
    fn three_byte_utf8_split_after_byte_2() {
        // '中' → [0xE4, 0xB8, 0xAD].  Split between the two continuation bytes.
        let content = "\u{4e2d}\u{6587}"; // 中文
        let raw: Vec<u8> = format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}{}"#,
            "\n"
        )
        .into_bytes();
        // Find [0xE4, 0xB8] and split after 0xB8.
        let split_pos = raw
            .windows(2)
            .position(|w| w == [0xE4, 0xB8])
            .map(|p| p + 2)
            .expect("中 continuation not found");
        assert_unicode_survives_split(content, split_pos);
    }

    #[test]
    fn four_byte_utf8_emoji_split_at_each_boundary() {
        // '🎉' = U+1F389 → UTF-8: [0xF0, 0x9F, 0x8E, 0x89].
        // Test splits after byte 1, 2, and 3 of the emoji sequence.
        let content = "party\u{1F389}time";
        let raw: Vec<u8> = format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}{}"#,
            "\n"
        )
        .into_bytes();
        let lead_pos = raw.iter().position(|&b| b == 0xF0).expect("🎉 not found");
        // After lead byte (1 byte in)
        assert_unicode_survives_split(content, lead_pos + 1);
        // After second byte (2 bytes in)
        assert_unicode_survives_split(content, lead_pos + 2);
        // After third byte (3 bytes in)
        assert_unicode_survives_split(content, lead_pos + 3);
    }

    #[test]
    fn mixed_ascii_and_unicode_across_multiple_chunks() {
        // "café 🎉" split in three parts: before é, between 🎉 bytes.
        let content = "caf\u{00e9} \u{1F389}";
        let raw: Vec<u8> = format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}{}"#,
            "\n"
        )
        .into_bytes();
        let pos_e = raw.iter().position(|&b| b == 0xC3).expect("é not found");
        let pos_emoji = raw.iter().position(|&b| b == 0xF0).expect("🎉 not found");

        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(&raw[..pos_e]);
        assert!(drain_complete_sse_lines_bytes(&mut buf).is_empty());
        buf.extend_from_slice(&raw[pos_e..pos_emoji + 2]);
        assert!(drain_complete_sse_lines_bytes(&mut buf).is_empty());
        buf.extend_from_slice(&raw[pos_emoji + 2..]);
        let events = drain_complete_sse_lines_bytes(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t == content),
            "mixed Unicode content corrupted: {:?}",
            events[0]
        );
    }

    #[test]
    fn sse_comment_keepalive_chunk_yields_liveness_without_content() {
        // A server that commits the SSE response and then keeps the connection
        // alive with comment lines while it prefills a long prompt (the SSE
        // spec's recommended keepalive, and what axum's `Sse::keep_alive`
        // emits).  Comments produce no `data:` event, but the bytes DID arrive
        // - the stream-idle watchdog must be reset, or a multi-minute local
        // prefill reads as a stale connection.  The chunk therefore yields one
        // empty TextDelta (a no-op for content, liveness for the watchdog) -
        // the same contract the Anthropic driver applies to its `ping` event.
        let mut buf = b": ping\n\n".to_vec();
        let events = drain_complete_sse_lines_bytes(&mut buf);
        assert_eq!(events.len(), 1, "a comment-only chunk must signal liveness");
        assert!(
            matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t.is_empty()),
            "the liveness signal must carry no content: {:?}",
            events[0]
        );
        assert!(
            buf.is_empty(),
            "the blank line after the comment is consumed"
        );

        // A real delta after the keepalives is unaffected.
        buf.extend_from_slice(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n");
        let events = drain_complete_sse_lines_bytes(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t == "hi"));
    }

    #[test]
    fn partial_line_chunk_yields_no_liveness() {
        // Bytes that do not complete a line are not a heartbeat: an SSE event
        // legitimately spans TCP packets, so a partial line must stay silent
        // (no watchdog reset) and remain buffered.
        let mut buf = b": pin".to_vec();
        assert!(drain_complete_sse_lines_bytes(&mut buf).is_empty());
        assert_eq!(buf, b": pin", "partial line must stay in the buffer");
    }

    #[test]
    fn crlf_line_ending_unicode_preserved() {
        // CRLF endings (Windows-style) must also work correctly.
        let content = "caf\u{00e9}";
        let json_line = format!(r#"data: {{"choices":[{{"delta":{{"content":"{content}"}}}}]}}"#);
        let raw: Vec<u8> = format!("{json_line}\r\n").into_bytes();

        let split_pos = raw.iter().position(|&b| b == 0xC3).expect("é not found");

        let mut buf: Vec<u8> = Vec::new();
        buf.extend_from_slice(&raw[..split_pos]);
        assert!(drain_complete_sse_lines_bytes(&mut buf).is_empty());
        buf.extend_from_slice(&raw[split_pos..]);
        let events = drain_complete_sse_lines_bytes(&mut buf);
        assert_eq!(events.len(), 1);
        assert!(
            matches!(&events[0], Ok(ResponseEvent::TextDelta(t)) if t == content),
            "CRLF: content corrupted: {:?}",
            events[0]
        );
    }

    #[test]
    fn reasoning_content_takes_priority_over_reasoning() {
        // When both fields are present (hypothetical), `reasoning_content` wins.
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "reasoning_content": "preferred",
                    "reasoning": "fallback"
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::ThinkingDelta(t) if t == "preferred"),
            "reasoning_content should take priority, got {ev:?}"
        );
    }

    #[test]
    fn openrouter_reasoning_empty_falls_through_to_text() {
        let v = serde_json::json!({
            "choices": [{
                "delta": {
                    "content": "hello",
                    "reasoning": ""
                }
            }]
        });
        let ev = parse_sse_chunk(&v).unwrap();
        assert!(
            matches!(&ev, ResponseEvent::TextDelta(t) if t == "hello"),
            "empty reasoning should fall through to text delta, got {ev:?}"
        );
    }
    /// RTE-011/012: a provider-qualified id (`via/<provider>/<vendor>/<model>`)
    /// goes on the wire exactly as the user wrote it, and an asked-again
    /// request after the provider refuses (a 503 from the service for an
    /// unavailable provider) carries the same id: sven never rewrites a model
    /// id on a retry. The refusal's message reaches the user.
    #[tokio::test]
    async fn a_qualified_model_id_survives_a_provider_refusal_and_the_message_reaches_the_user() {
        use sven_test_support::http::{Response, Server};
        let server = Server::sequence(vec![
            Response::json(
                503,
                r#"{"error":{"type":"server_error","code":"provider_unavailable","message":"the provider `koala` cannot serve `qwen/qwen4-35b-a3b` now"}}"#,
            ),
            Response::json(503, r#"{"error":{"message":"still busy"}}"#),
        ]);
        let id = "via/koala/qwen/qwen4-35b-a3b";
        let cfg = ModelConfig {
            provider: "sven".into(),
            name: id.into(),
            ..ModelConfig::default()
        };
        let provider = OpenAICompatProvider::for_driver(
            sven_model::get_driver("sven").unwrap(),
            &cfg,
            Some("k".into()),
            &format!("{}/v1", server.url()),
            None,
        );

        let first = provider
            .complete(CompletionRequest::default())
            .await
            .err()
            .expect("a 503 is an error")
            .to_string();
        assert!(
            first.contains("the provider `koala` cannot serve"),
            "{first}"
        );
        assert!(provider
            .complete(CompletionRequest::default())
            .await
            .is_err());

        let sent: Vec<String> = server
            .requests()
            .iter()
            .map(|r| {
                serde_json::from_slice::<Value>(&r.body).expect("a JSON body")["model"]
                    .as_str()
                    .expect("a model id")
                    .to_string()
            })
            .collect();
        assert_eq!(sent, [id, id]);
    }
}
