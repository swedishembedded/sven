// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Which OCR model `document_convert` and `sven document convert` use.
//!
//! The model comes from, in order: the explicit request, the model the person
//! prefers (their service names it with each message), `ocr.model`, and
//! DeepSeek-OCR-2 (or else any OCR model) discovered on the reachable
//! providers. A loose name ("deepseek ocr v2") is matched to the configured
//! `ocr.models` aliases and to what the providers report they serve. Nothing
//! falls back to a chat model: when no OCR model can be had the caller gets
//! [`NoOcrModel::Unavailable`] and must tell the user.
//!
//! Swedish Embedded AB implements model routing for document pipelines for its
//! clients. If your team needs expertise in running OCR models across several
//! servers then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use async_trait::async_trait;
use sven_document::{match_model, Candidate, MatchError};
use sven_model::ModelProvider;
use sven_model_drivers::reachable::Sources;
use sven_tools_document::{NoOcrModel, OcrModel, OcrModels};

use crate::config::OcrConfig;
use crate::Config;

/// What is tried when neither the request nor `ocr.model` names a model.
const DEFAULT_QUERY: &str = "deepseek ocr 2";

/// Marks a candidate that is a model of the service the session is signed
/// in to (`sven rc`), reached with the session's own endpoint and key.
const SERVICE: &str = "service:";

/// Conversion options with the `ocr` section's values over the defaults.
pub fn convert_options(ocr: &OcrConfig) -> sven_document::ConvertOptions {
    let mut o = sven_document::ConvertOptions::default();
    if let Some(v) = ocr.concurrency {
        o.concurrency = v;
    }
    if let Some(v) = ocr.dpi {
        o.dpi = v;
    }
    if let Some(v) = ocr.max_tokens {
        o.max_tokens = v;
    }
    if let Some(v) = ocr.pages_per_request {
        o.pages_per_request = v;
    }
    if let Some(v) = ocr.layout.as_deref().and_then(|v| v.parse().ok()) {
        o.layout = v;
    }
    if let Some(v) = &ocr.prompt {
        o.prompt = v.clone();
    }
    o
}

pub struct ConfigOcrModels {
    config: Config,
    /// The model the person prefers, as their service names it with each
    /// message; tried before `ocr.model`.
    preferred: Option<sven_tool_api::preference::PreferredModel>,
    /// Where OCR models are discovered: by default everywhere this user can
    /// reach, the host's local servers and stored keys included.
    sources: Sources,
}

impl ConfigOcrModels {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            preferred: None,
            sources: Sources::User,
        }
    }

    /// Discovers OCR models in `sources` only.
    #[must_use]
    pub fn discovering_in(mut self, sources: Sources) -> Self {
        self.sources = sources;
        self
    }

    /// Reads documents nobody named a model for with the model `preferred`
    /// holds, when it holds one, before `ocr.model`.
    #[must_use]
    pub fn preferring(mut self, preferred: sven_tool_api::preference::PreferredModel) -> Self {
        self.preferred = Some(preferred);
        self
    }

    /// Configured aliases first, then every OCR model a reachable provider
    /// reports (an id containing "ocr").
    async fn candidates(&self) -> (Vec<Candidate>, Vec<String>) {
        let mut out: Vec<Candidate> = self
            .config
            .ocr
            .models
            .iter()
            .filter_map(|(alias, specs)| {
                Some(Candidate {
                    spec: specs.as_slice().first()?.to_string(),
                    alias: Some(alias.clone()),
                })
            })
            .collect();
        // A session of the sven service: every model it lists that reads
        // images and writes text reads documents, by its id or a loose name.
        for id in self.service_readers().await {
            out.push(Candidate {
                spec: format!("{SERVICE}{id}"),
                alias: None,
            });
        }
        let found =
            sven_model_drivers::reachable::reachable_models(&self.config.providers, self.sources)
                .await;
        for m in found.models {
            if m.id.to_lowercase().contains("ocr") && !out.iter().any(|c| c.spec == m.reference) {
                out.push(Candidate {
                    spec: m.reference,
                    alias: None,
                });
            }
        }
        let problems = found
            .problems
            .into_iter()
            .map(|p| format!("{}: {}", p.source, p.problem))
            .collect();
        (out, problems)
    }

    async fn named(&self, wanted: &str) -> Result<OcrModel, NoOcrModel> {
        if let Some(specs) = self.config.ocr.models.get(wanted) {
            return self.build(wanted, &specs.as_slice()).await;
        }
        let (candidates, problems) = self.candidates().await;
        match match_model(wanted, &candidates) {
            Ok(found) => {
                let specs = self
                    .config
                    .ocr
                    .models
                    .get(found.alias.as_deref().unwrap_or_default());
                match specs {
                    Some(s) => self.build(&found.spec, &s.as_slice()).await,
                    None => self.build(&found.spec, &[found.spec.as_str()]).await,
                }
            }
            // A full spec the providers do not list (an OpenRouter model, say).
            Err(MatchError::NoMatch { .. })
                if wanted.contains('/') && self.config.tools.media.service.is_none() =>
            {
                self.build(wanted, &[wanted]).await
            }
            Err(MatchError::NoMatch { .. }) if candidates.is_empty() => {
                Err(NoOcrModel::Unavailable {
                    reason: unavailable_reason(&problems),
                })
            }
            Err(e) => Err(NoOcrModel::Refused(e.to_string())),
        }
    }

    async fn discovered(&self) -> Result<OcrModel, NoOcrModel> {
        let (candidates, problems) = self.candidates().await;
        if candidates.is_empty() {
            return Err(NoOcrModel::Unavailable {
                reason: unavailable_reason(&problems),
            });
        }
        // Only a model made for OCR is picked unasked: never one of the
        // service's general vision models, whose cost the person did not
        // choose.
        let ocr: Vec<Candidate> = candidates
            .into_iter()
            .filter(|c| c.alias.is_some() || c.spec.to_lowercase().contains("ocr"))
            .collect();
        if ocr.is_empty() {
            return Err(NoOcrModel::Unavailable {
                reason: "no OCR model is configured or served by name; name a model that reads \
                         images"
                    .into(),
            });
        }
        let pick = match_model(DEFAULT_QUERY, &ocr)
            .cloned()
            .or_else(|_| {
                // No OCR-2: any one OCR model is what the user has on offer.
                ocr.first().cloned().ok_or(MatchError::NoMatch {
                    query: String::new(),
                    choices: vec![],
                })
            })
            .map_err(|e| NoOcrModel::Refused(e.to_string()))?;
        self.build(&pick.spec, &[pick.spec.as_str()]).await
    }

    /// The models of the service the session is signed in to that read
    /// images and write text; none outside such a session, or when the
    /// service cannot be asked.
    async fn service_readers(&self) -> Vec<String> {
        let Some(service) = &self.config.tools.media.service else {
            return Vec::new();
        };
        let client = sven_model_drivers::invoke::InvocationClient::new(
            &service.base_url,
            &service.api_key,
            self.config.tools.media.session.clone(),
        );
        match client.models().await {
            Ok(models) => models
                .into_iter()
                .filter(|m| {
                    m.input.iter().any(|i| i == "image") && m.output.iter().any(|o| o == "text")
                })
                .map(|m| m.id)
                .collect(),
            Err(e) => {
                tracing::warn!("the service's models could not be listed: {e:#}");
                Vec::new()
            }
        }
    }

    /// Model `id` of the service the session is signed in to, reached with
    /// the session's endpoint and key, its calls recorded under the session.
    async fn build_service(&self, id: &str) -> Result<OcrModel, NoOcrModel> {
        let service =
            self.config
                .tools
                .media
                .service
                .as_ref()
                .ok_or_else(|| NoOcrModel::Unavailable {
                    reason: "this session is not signed in to a service".into(),
                })?;
        let cfg = sven_model_drivers::ModelConfig {
            provider: "openai".into(),
            name: id.to_string(),
            base_url: Some(service.base_url.clone()),
            api_key: Some(service.api_key.clone()),
            session: self.config.tools.media.session.clone(),
            ..sven_model_drivers::ModelConfig::default()
        };
        let provider: Arc<dyn ModelProvider> = Arc::from(
            sven_model_drivers::from_config_probed(&cfg)
                .await
                .map_err(|e| NoOcrModel::Unavailable {
                    reason: format!("model '{id}' cannot be set up: {e}"),
                })?,
        );
        if !provider.supports_images() {
            return Err(NoOcrModel::Unavailable {
                reason: format!("model '{id}' does not read images"),
            });
        }
        Ok(OcrModel {
            spec: id.to_string(),
            providers: vec![provider],
        })
    }

    /// Providers for `specs` (replicas of one model), checked to take images
    /// and, when local, to be answering.
    async fn build(&self, identity: &str, specs: &[&str]) -> Result<OcrModel, NoOcrModel> {
        if let [one] = specs {
            if let Some(id) = one.strip_prefix(SERVICE) {
                return self.build_service(id).await;
            }
        }
        let mut providers: Vec<Arc<dyn ModelProvider>> = Vec::new();
        for spec in specs {
            let cfg = self.config.resolve_model(spec);
            // What the model reads is its listing's to say (OpenRouter's
            // `input_modalities`), read when nothing else has said it.
            let provider: Arc<dyn ModelProvider> = Arc::from(
                sven_model_drivers::from_config_probed(&cfg)
                    .await
                    .map_err(|e| NoOcrModel::Unavailable {
                        reason: format!("model '{spec}' cannot be set up: {e}"),
                    })?,
            );
            if !provider.supports_images() {
                return Err(NoOcrModel::Unavailable {
                    reason: format!(
                        "model '{spec}' does not accept images; declare `input_modalities: [text, image]` on its provider entry or pick an OCR model"
                    ),
                });
            }
            if provider.is_local() && provider.discover().await.is_none() {
                return Err(NoOcrModel::Unavailable {
                    reason: format!("the server for '{spec}' is not answering"),
                });
            }
            providers.push(provider);
        }
        Ok(OcrModel {
            spec: identity.to_string(),
            providers,
        })
    }
}

fn unavailable_reason(problems: &[String]) -> String {
    if problems.is_empty() {
        "none configured in `ocr.model` and none served by any configured provider".into()
    } else {
        format!(
            "none configured in `ocr.model`, none served by a reachable provider ({})",
            problems.join("; ")
        )
    }
}

#[async_trait]
impl OcrModels for ConfigOcrModels {
    async fn resolve(&self, requested: Option<&str>) -> Result<OcrModel, NoOcrModel> {
        let preferred = self
            .preferred
            .as_ref()
            .and_then(sven_tool_api::preference::PreferredModel::get);
        match requested
            .or(preferred.as_deref())
            .or(self.config.ocr.model.as_deref())
        {
            Some(wanted) => self.named(wanted).await,
            None => self.discovered().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resolves OCR models from `config` alone: the servers and keys of the
    /// host running the tests are never asked.
    fn resolver(config: Config) -> ConfigOcrModels {
        ConfigOcrModels::new(config).discovering_in(Sources::Configured)
    }

    /// A session of the sven service (as `sven rc` gives one): its endpoint
    /// and key, and the conversation its calls are for.
    async fn signed_in() -> (sven_tools_media::fake::Fake, Config) {
        let fake = sven_tools_media::fake::serve(0).await;
        let mut config = Config::default();
        config.tools.media.service = Some(sven_tools_media::MediaEndpoint {
            base_url: fake.base_url.clone(),
            api_key: "k".into(),
        });
        config.tools.media.session = Some("conv-1".into());
        (fake, config)
    }

    #[tokio::test]
    async fn a_session_of_the_service_reads_documents_with_a_vision_model_it_lists() {
        let (_fake, config) = signed_in().await;
        let models = resolver(config);
        // By its id, as `models` lists it, and by a loose name.
        for wanted in ["vision/a", "vision a"] {
            let model = models
                .resolve(Some(wanted))
                .await
                .unwrap_or_else(|e| panic!("{wanted}: {e:?}"));
            assert_eq!(model.spec, "vision/a", "{wanted}");
            assert_eq!(model.providers.len(), 1);
            assert!(model.providers[0].supports_images());
        }
        // A model that reads no images (speech) does not read documents.
        assert!(models.resolve(Some("openai/tts")).await.is_err());
    }

    /// A model of a configured provider (OpenRouter, say) whose listing
    /// says it reads images is an OCR model as named, with nothing declared
    /// by hand.
    #[tokio::test]
    async fn a_provider_model_its_listing_says_reads_images_reads_documents_as_named() {
        let fake = sven_tools_media::fake::serve(0).await;
        let config: Config = serde_yaml::from_str(&format!(
            "providers:\n  or:\n    name: openai\n    base_url: {}\n    api_key: k\n",
            fake.base_url
        ))
        .unwrap();
        let model = resolver(config)
            .resolve(Some("or/vision/a"))
            .await
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert!(model.providers[0].supports_images());
    }

    /// The model the person prefers (their service names it with each
    /// message) reads documents nobody named a model for, over `ocr.model`;
    /// a model named in the request still wins.
    #[tokio::test]
    async fn the_person_s_preferred_model_reads_what_no_request_names() {
        let (_fake, mut config) = signed_in().await;
        config.ocr.model = Some("openai/tts".into());
        let preferred = sven_tool_api::preference::PreferredModel::default();
        let models = resolver(config).preferring(preferred.clone());
        preferred.set(Some("vision/a"));
        let model = models
            .resolve(None)
            .await
            .unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(model.spec, "vision/a");
        // Named in the request: that one.
        assert!(models.resolve(Some("openai/tts")).await.is_err());
        // Cleared: `ocr.model` again (here a model that reads no images).
        preferred.set(None);
        assert!(models.resolve(None).await.is_err());
    }

    #[tokio::test]
    async fn without_a_name_a_session_of_the_service_never_picks_an_arbitrary_vision_model() {
        let (_fake, config) = signed_in().await;
        match resolver(config).resolve(None).await {
            Err(NoOcrModel::Unavailable { reason }) => {
                assert!(reason.contains("name a model"), "{reason}");
            }
            other => panic!("expected no model, got {:?}", other.map(|m| m.spec)),
        }
    }
}
