// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable agent-to-model
// integration for its clients. If your team needs expertise in model-provider
// middleware then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A provider wrapped to change what a completion does - record it, hold it
//! to a budget - and nothing else.
//!
//! [`Intercepted`] answers every question about the model from the provider
//! it wraps and hands each completion to its [`Intercept`]. It is the one
//! place a wrapper forwards [`ModelProvider`], so a method added to the trait
//! is forwarded here once instead of falling back to its default in each
//! wrapper that forgot it.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use sven_model::catalog::{ImageLimits, InputModality};
use sven_model::{
    CompletionRequest, ModelCatalogEntry, ModelChange, ModelProvider, ResponseStream,
    SamplingControls, ServedModels,
};

/// What a wrapper does to a completion of the provider it wraps.
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
pub trait Intercept: sven_rt::MaybeSend + sven_rt::MaybeSync {
    /// Completes `req` on `inner`, doing what the wrapper adds before and
    /// around it.
    async fn complete(
        &self,
        inner: &dyn ModelProvider,
        req: CompletionRequest,
    ) -> Result<ResponseStream>;
}

/// `inner`, with each completion handed to `intercept`.
pub struct Intercepted<I> {
    pub(crate) inner: Arc<dyn ModelProvider>,
    pub(crate) intercept: I,
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl<I: Intercept> ModelProvider for Intercepted<I> {
    async fn complete(&self, req: CompletionRequest) -> Result<ResponseStream> {
        self.intercept.complete(&*self.inner, req).await
    }

    fn name(&self) -> &str {
        self.inner.name()
    }

    fn model_name(&self) -> &str {
        self.inner.model_name()
    }

    async fn list_models(&self) -> Result<Vec<ModelCatalogEntry>> {
        self.inner.list_models().await
    }

    async fn discover(&self) -> Option<ServedModels> {
        self.inner.discover().await
    }

    fn take_model_change(&self) -> Option<ModelChange> {
        self.inner.take_model_change()
    }

    fn tool_support(&self) -> Option<bool> {
        self.inner.tool_support()
    }

    fn supports_tool_choice_none(&self) -> bool {
        self.inner.supports_tool_choice_none()
    }

    fn sampling_controls(&self) -> SamplingControls {
        self.inner.sampling_controls()
    }

    fn listed_sampling_controls(&self) -> Option<SamplingControls> {
        self.inner.listed_sampling_controls()
    }

    fn sampling_best_effort(&self) -> bool {
        self.inner.sampling_best_effort()
    }

    fn endpoint_host(&self) -> Option<String> {
        self.inner.endpoint_host()
    }

    fn is_local(&self) -> bool {
        self.inner.is_local()
    }

    fn catalog_max_output_tokens(&self) -> Option<u32> {
        self.inner.catalog_max_output_tokens()
    }

    fn catalog_context_window(&self) -> Option<u32> {
        self.inner.catalog_context_window()
    }

    fn config_context_window(&self) -> Option<u32> {
        self.inner.config_context_window()
    }

    fn config_max_output_tokens(&self) -> Option<u32> {
        self.inner.config_max_output_tokens()
    }

    async fn probe_context_window(&self) -> Option<u32> {
        self.inner.probe_context_window().await
    }

    fn input_modalities(&self) -> Vec<InputModality> {
        self.inner.input_modalities()
    }

    fn input_modalities_reported(&self) -> bool {
        self.inner.input_modalities_reported()
    }

    fn image_limits(&self) -> ImageLimits {
        self.inner.image_limits()
    }

    fn supports_images(&self) -> bool {
        self.inner.supports_images()
    }

    fn supports_audio(&self) -> bool {
        self.inner.supports_audio()
    }
}
