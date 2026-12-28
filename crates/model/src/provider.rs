// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
use async_trait::async_trait;
use futures::Stream;
use std::pin::Pin;

pub use sven_vocab::AdapterRef;

use crate::{
    catalog::{ImageLimits, InputModality, ModelCatalogEntry},
    CompletionRequest, ResponseEvent,
};

/// A model's streamed answer. `Send` natively; in a browser, where the
/// stream is the page's own `fetch`, it is not.
#[cfg(not(target_arch = "wasm32"))]
pub type ResponseStream = Pin<Box<dyn Stream<Item = anyhow::Result<ResponseEvent>> + Send>>;
/// A model's streamed answer. `Send` natively; in a browser, where the
/// stream is the page's own `fetch`, it is not.
#[cfg(target_arch = "wasm32")]
pub type ResponseStream = Pin<Box<dyn Stream<Item = anyhow::Result<ResponseEvent>>>>;

/// A change the live server made under a running session: another adapter was
/// applied (or removed) for the bound model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChange {
    pub model: String,
    pub from: Option<AdapterRef>,
    pub to: Option<AdapterRef>,
    /// The context window the server reports after the change.
    pub context_window: Option<u32>,
}

/// One model a server reports it is serving right now.
///
/// Every field except `id` is optional because servers differ in what they
/// advertise and older servers advertise nothing beyond the id. `None` always
/// means "not reported", never "no" - callers fall back to configuration, then
/// to "no limit known".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServedModel {
    pub id: String,
    /// Total context window the server loaded this model with, in tokens.
    pub context_length: Option<u32>,
    /// Largest completion the server will produce for this model, in tokens.
    pub max_output_tokens: Option<u32>,
    /// Whether the model supports tool calling: `Some` only when the server
    /// advertised a capability list, `None` when it said nothing.
    pub tools: Option<bool>,
    /// The raw capability names the server advertised, unfiltered.
    pub capabilities: Option<Vec<String>>,
    /// What the model accepts besides text, when the server says
    /// (`architecture.input_modalities` or `capabilities`).
    pub input_modalities: Option<Vec<InputModality>>,
    /// The most images (and pixels over them) one request may carry, as far
    /// as the server states it; a field it left out is unknown.
    pub image_limits: ImageLimits,
    /// The adapter currently applied to this model, when the server reports one.
    pub adapter: Option<AdapterRef>,
    /// The sampling controls the server says it applies to this model
    /// (`supported_parameters` or `capabilities` naming them); empty when it
    /// names none.
    pub sampling: crate::SamplingControls,
    /// Whether the server listed the controls it applies at all (a
    /// `supported_parameters` entry): an empty
    /// [`Self::sampling`] then means a model that applies none, not one the
    /// server said nothing about.
    pub sampling_listed: bool,
    /// Whether the server holds a call's arguments to a tool's schema, when
    /// it says so (`supported_parameters` or `capabilities` naming
    /// `strict_tools`). `None` is "not reported"; no server says "no".
    pub strict_tools: Option<bool>,
    /// What the server holds an answer to, when it says: `structured_outputs`
    /// is [`crate::StructuredOutput::Schema`], `response_format` alone is
    /// [`crate::StructuredOutput::Json`]. A model list that names its
    /// parameters (`supported_parameters`) and names neither is
    /// [`crate::StructuredOutput::None`]; with no such list the fact is `None`
    /// ("not reported"), never "none".
    pub structured_output: Option<crate::StructuredOutput>,
}

/// What a server reports it is serving, in the order it reported it.
pub type ServedModels = Vec<ServedModel>;

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait ModelProvider: sven_rt::MaybeSend + sven_rt::MaybeSync {
    /// Human-readable provider name for status display.
    fn name(&self) -> &str;

    /// Model identifier as reported to users.
    fn model_name(&self) -> &str;

    /// Send a completion request and return a streaming response.
    async fn complete(&self, req: CompletionRequest) -> anyhow::Result<ResponseStream>;

    /// List all models this provider's endpoint serves.
    ///
    /// The default implementation returns what the endpoint last served, from
    /// the catalog cache. A driver that can ask its endpoint overrides this,
    /// returns the endpoint's answer and records it with
    /// [`crate::catalog::cache_update`]; when the endpoint cannot be asked it
    /// returns the error, never invented entries.
    async fn list_models(&self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        let provider = self.name();
        let entries = crate::catalog::served_models()
            .into_iter()
            .filter(|e| e.provider == provider)
            .collect();
        Ok(entries)
    }

    /// Ask the live server which models it is serving right now.
    ///
    /// Unlike [`Self::list_models`], which may answer from the catalog cache, this
    /// reports only what the server itself says, so a model loaded or an
    /// adapter swapped after sven started is visible. Returns `None` when the
    /// provider has no discovery endpoint or the server did not answer in
    /// time; it never fails a turn. The default implementation returns `None`.
    async fn discover(&self) -> Option<ServedModels> {
        None
    }

    /// The change the live server made to the bound model (a different
    /// adapter applied) since the last call, if a probe saw one. Taking it
    /// clears it, and several changes between two calls coalesce into one from
    /// the first adapter seen to the last. The initial probe is a baseline,
    /// not a change. The default is `None`.
    fn take_model_change(&self) -> Option<ModelChange> {
        None
    }

    /// The two facts of the bound model about constrained answers, as far as
    /// anything says: a person's configuration, the server's model list, the
    /// driver's own documents, in that order. Each is "not reported" where
    /// none does.
    fn model_facts(&self) -> crate::ModelFacts {
        crate::ModelFacts::NOT_REPORTED
    }

    /// Whether the served model supports tool calling, when the server said:
    /// `None` is "not reported", never "no". The default is `None`.
    fn tool_support(&self) -> Option<bool> {
        None
    }

    /// Whether the provider takes `tool_choice: none`: the tool definitions
    /// are offered (and so part of the prompt a cache can match) but the
    /// model must not call one. A provider that does not is never sent
    /// [`crate::ToolChoice::None`]; callers leave the tools out instead.
    fn supports_tool_choice_none(&self) -> bool {
        false
    }

    /// The sampling controls this provider honours: a request that sets one
    /// outside this set is refused before it is sent, unless
    /// [`Self::sampling_best_effort`] allows sending it anyway.
    ///
    /// The default is every control: a provider that reads
    /// [`crate::CompletionRequest::sampling`] itself (an in-process model, a
    /// test double) sees each control and answers for it. A driver that
    /// translates the request for a server declares only what that server is
    /// known to apply, by its protocol or because it said so.
    fn sampling_controls(&self) -> crate::SamplingControls {
        crate::SamplingControls::ALL
    }

    /// The controls the server itself lists for this model, when it lists
    /// any: authoritative over [`Self::sampling_controls`], which is the
    /// driver's claim for models it knows nothing of. A request whose
    /// controls are a convenience (greedy decoding) consults it to send none
    /// to a model that decodes greedily by construction.
    fn listed_sampling_controls(&self) -> Option<crate::SamplingControls> {
        None
    }

    /// Whether the configuration allows sending sampling controls this
    /// provider does not declare it honours, on the understanding that they
    /// may be ignored. Off by default; a run that does it warns once and
    /// records them as sent, not honoured.
    fn sampling_best_effort(&self) -> bool {
        false
    }

    /// The host (and port) of the server this provider talks to, for naming
    /// it in errors. `None` when the provider has no network endpoint.
    fn endpoint_host(&self) -> Option<String> {
        None
    }

    /// Whether the server runs on the user's own hardware, per the driver
    /// registry. A local server can take minutes to answer a long prompt, so
    /// its stall limits are more generous than a hosted API's.
    fn is_local(&self) -> bool {
        crate::registry::get_driver(self.name()).is_some_and(|driver| driver.local)
    }

    /// Maximum output tokens for this provider/model combination.
    ///
    /// Reads from what the endpoint served; `None` if it served no cap.
    fn catalog_max_output_tokens(&self) -> Option<u32> {
        crate::catalog::lookup(self.name(), self.model_name()).and_then(|e| e.max_output_tokens)
    }

    /// Context window size for this provider/model combination.
    ///
    /// Reads from what the endpoint served; `None` if it served no window.
    fn catalog_context_window(&self) -> Option<u32> {
        crate::catalog::lookup(self.name(), self.model_name()).and_then(|e| e.context_window)
    }

    /// Config-specified total context window (overrides catalog when set).
    ///
    /// Returns the `max_tokens` value from the user's config, which represents
    /// the total context window (input + output) for this model.  Used for
    /// compaction budget decisions.  Returns `None` when the user did not
    /// explicitly configure a context window; callers should then fall back to
    /// [`Self::catalog_context_window`] or a conservative default.
    fn config_context_window(&self) -> Option<u32> {
        None
    }

    /// Config-specified output token limit (overrides catalog when set).
    ///
    /// Returns the resolved output token cap derived from the user's config:
    /// - `max_output_tokens` if explicitly set, else
    /// - `max_tokens` (total) used as backward-compatible output cap.
    ///
    /// Returns `None` when neither is configured; callers should then fall back
    /// to [`Self::catalog_max_output_tokens`] or a conservative default.
    fn config_max_output_tokens(&self) -> Option<u32> {
        None
    }

    /// Query the live API for the actual context window in use.
    ///
    /// Default implementation returns `None` (no live probe available).
    /// Override in providers that expose a properties or info endpoint -
    /// e.g. llama.cpp-compatible servers expose `GET /props` which includes
    /// the loaded `n_ctx` value.
    ///
    /// Returns `Some(n_ctx)` when the probe succeeds, `None` otherwise.
    /// A `Some(0)` result is treated as "unknown" by callers.
    async fn probe_context_window(&self) -> Option<u32> {
        None
    }

    /// Input modalities supported by this provider/model combination.
    ///
    /// Reads from what the endpoint served.  Returns `[Text]` when the model is not
    /// found, to be conservative (avoid sending images to unknown models).
    fn input_modalities(&self) -> Vec<InputModality> {
        crate::catalog::lookup(self.name(), self.model_name())
            .map(|e| e.input_modalities)
            .unwrap_or_else(|| vec![InputModality::Text])
    }

    /// Whether the endpoint (or the configuration) has said which inputs the
    /// model takes. `false` means [`Self::input_modalities`] is only the
    /// conservative guess, so a refusal built on it must say the modalities
    /// are unreported, never that the model is text-only.
    fn input_modalities_reported(&self) -> bool {
        crate::catalog::lookup(self.name(), self.model_name()).is_some()
    }

    /// The per-request image limits the endpoint stated for this model;
    /// unknown fields stay `None`. Callers hold a request's images to them
    /// with [`crate::sanitize::limit_images`]. The default is unknown.
    fn image_limits(&self) -> ImageLimits {
        ImageLimits::default()
    }

    /// Returns `true` if this model supports image input.
    fn supports_images(&self) -> bool {
        self.input_modalities().contains(&InputModality::Image)
    }

    /// Returns `true` if this model supports audio input natively.
    ///
    /// Callers use this to decide between attaching raw audio and falling
    /// back to a text transcript (see `sven-tools-fs`' `attach_file` tool).
    fn supports_audio(&self) -> bool {
        self.input_modalities().contains(&InputModality::Audio)
    }
}

impl crate::SamplingParams {
    /// The controls these parameters set that `provider` does not declare it
    /// honours: sending them is refused, unless the provider's configuration
    /// allows best effort.
    #[must_use]
    pub fn unhonoured_by(&self, provider: &dyn ModelProvider) -> crate::SamplingControls {
        self.controls().without(provider.sampling_controls())
    }
}
