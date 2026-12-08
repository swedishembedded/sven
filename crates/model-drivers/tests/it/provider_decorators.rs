// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for dependable agent-to-model
// integration for its clients. If your team needs expertise in model-provider
// middleware then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A provider wrapped to record its requests or to hold it to a run budget
//! still describes the model exactly as the provider it wraps does: the
//! wrapper changes what a completion does, never what the session is told
//! about the model.

use std::sync::Arc;

use sven_model::catalog::ImageLimits;
use sven_model::{
    AdapterRef, CompletionRequest, InputModality, ModelCatalogEntry, ModelChange, ModelProvider,
    ResponseStream, SamplingControl, SamplingControls, ServedModel, ServedModels,
};
use sven_model_drivers::request_log::{RecordingProvider, RequestLog};
use sven_model_drivers::run_budget::{BudgetedProvider, RunBudget, RunBudgetLimits};

/// A provider whose every answer differs from the trait's default, so a
/// wrapper that falls back to a default instead of asking it is seen.
struct Distinct;

#[async_trait::async_trait]
impl ModelProvider for Distinct {
    fn name(&self) -> &str {
        "distinct-provider"
    }
    fn model_name(&self) -> &str {
        "distinct-model"
    }
    async fn complete(&self, _req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        anyhow::bail!("not asked in this test")
    }
    async fn list_models(&self) -> anyhow::Result<Vec<ModelCatalogEntry>> {
        Ok(vec![ModelCatalogEntry {
            context_window: Some(11),
            max_output_tokens: Some(12),
            ..ModelCatalogEntry::bare("distinct-provider", "listed")
        }])
    }
    async fn discover(&self) -> Option<ServedModels> {
        Some(vec![ServedModel {
            id: "served".into(),
            context_length: Some(13),
            ..ServedModel::default()
        }])
    }
    fn take_model_change(&self) -> Option<ModelChange> {
        Some(ModelChange {
            model: "distinct-model".into(),
            from: None,
            to: Some(AdapterRef {
                id: "adapter".into(),
                digest: "digest".into(),
            }),
            context_window: Some(14),
        })
    }
    fn tool_support(&self) -> Option<bool> {
        Some(false)
    }
    fn supports_tool_choice_none(&self) -> bool {
        true
    }
    fn sampling_controls(&self) -> SamplingControls {
        SamplingControls::of(&[SamplingControl::TopK])
    }
    fn listed_sampling_controls(&self) -> Option<SamplingControls> {
        Some(SamplingControls::of(&[SamplingControl::Seed]))
    }
    fn sampling_best_effort(&self) -> bool {
        true
    }
    fn endpoint_host(&self) -> Option<String> {
        Some("distinct.invalid:1".into())
    }
    fn is_local(&self) -> bool {
        true
    }
    fn catalog_max_output_tokens(&self) -> Option<u32> {
        Some(15)
    }
    fn catalog_context_window(&self) -> Option<u32> {
        Some(16)
    }
    fn config_context_window(&self) -> Option<u32> {
        Some(17)
    }
    fn config_max_output_tokens(&self) -> Option<u32> {
        Some(18)
    }
    async fn probe_context_window(&self) -> Option<u32> {
        Some(19)
    }
    fn input_modalities(&self) -> Vec<InputModality> {
        vec![
            InputModality::Text,
            InputModality::Image,
            InputModality::Audio,
        ]
    }
    fn input_modalities_reported(&self) -> bool {
        true
    }
    fn image_limits(&self) -> ImageLimits {
        ImageLimits {
            max_images: Some(2),
            max_pixels: Some(20),
        }
    }
}

/// Everything a provider says about its model, as text.
async fn description(p: &dyn ModelProvider) -> Vec<String> {
    vec![
        format!("name {}", p.name()),
        format!("model_name {}", p.model_name()),
        format!("list_models {:?}", p.list_models().await.unwrap()),
        format!("discover {:?}", p.discover().await),
        format!("take_model_change {:?}", p.take_model_change()),
        format!("tool_support {:?}", p.tool_support()),
        format!(
            "supports_tool_choice_none {}",
            p.supports_tool_choice_none()
        ),
        format!("sampling_controls {:?}", p.sampling_controls()),
        format!(
            "listed_sampling_controls {:?}",
            p.listed_sampling_controls()
        ),
        format!("sampling_best_effort {}", p.sampling_best_effort()),
        format!("endpoint_host {:?}", p.endpoint_host()),
        format!("is_local {}", p.is_local()),
        format!(
            "catalog_max_output_tokens {:?}",
            p.catalog_max_output_tokens()
        ),
        format!("catalog_context_window {:?}", p.catalog_context_window()),
        format!("config_context_window {:?}", p.config_context_window()),
        format!(
            "config_max_output_tokens {:?}",
            p.config_max_output_tokens()
        ),
        format!("probe_context_window {:?}", p.probe_context_window().await),
        format!("input_modalities {:?}", p.input_modalities()),
        format!(
            "input_modalities_reported {}",
            p.input_modalities_reported()
        ),
        format!("image_limits {:?}", p.image_limits()),
        format!("supports_images {}", p.supports_images()),
        format!("supports_audio {}", p.supports_audio()),
    ]
}

#[tokio::test]
async fn a_recorded_provider_describes_its_model_as_the_one_it_wraps() {
    let dir = tempfile::tempdir().unwrap();
    let log = RequestLog::open(&dir.path().join("requests.jsonl")).unwrap();
    let wrapped = RecordingProvider::new(Arc::new(Distinct), log);
    assert_eq!(description(&wrapped).await, description(&Distinct).await);
}

#[tokio::test]
async fn a_budgeted_provider_describes_its_model_as_the_one_it_wraps() {
    let budget = RunBudget::new(RunBudgetLimits::default());
    let wrapped = BudgetedProvider::new(Arc::new(Distinct), budget);
    assert_eq!(description(&wrapped).await, description(&Distinct).await);
}
