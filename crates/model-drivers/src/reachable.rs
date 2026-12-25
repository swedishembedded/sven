// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for running agents across local
// and hosted models at once, with every usable model one name away, for its
// clients. If your team needs expertise in multi-provider LLM setups then you
// can procure our services by sending an email to info@swedishembedded.com.
//! Every model this user can use right now, and the name `--model` takes for
//! each.
//!
//! The sources are the local servers that answer (a brain server found from
//! its connection record, and ollama, vLLM and LM Studio on their default
//! ports), every `providers:` entry, and every hosted provider with a stored
//! key (`sven auth set`) or a sign-in (`sven auth login`, as `sven`). Each
//! is asked for its model list; one that does not answer, or refuses its key,
//! is reported as a problem rather than dropped.

use std::time::Duration;

use serde::Serialize;
use sven_model::registry::{self, ModelListing};
use sven_model::{ServedModel, ServedModels};

use crate::api_key::{effective_base_url, resolve_api_key};
use crate::config::{ModelConfig, Providers};
use crate::discovery::{fetch_served_models, is_local_endpoint, parse_served_models};

/// How long a hosted provider may take to list its models.
const HOSTED_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a local server may take to list its models.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(2);

/// Local servers asked even when nothing names them, by driver id.
pub const LOCAL_DRIVERS: [&str; 4] = ["brain", "ollama", "vllm", "lmstudio"];

/// Whether models reached through `cfg` run on this machine or a private
/// network: a local server's driver, or a base address that is local. Read
/// from the configuration only, so a menu can say it without probing.
#[must_use]
pub fn runs_locally(cfg: &ModelConfig) -> bool {
    LOCAL_DRIVERS.contains(&cfg.provider.as_str())
        || cfg.base_url.as_deref().is_some_and(is_local_endpoint)
}

/// One model that can be used now.
#[derive(Clone, Debug, Serialize)]
pub struct ReachableModel {
    /// What `--model` takes for it: `<provider or entry>/<model id>`.
    pub reference: String,
    /// The driver id or `providers:` entry it is reached through.
    pub source: String,
    /// The model id its server uses.
    pub id: String,
    /// The context window the server reports, when it reports one.
    pub context_length: Option<u32>,
    /// The output cap the server reports, when it reports one.
    pub max_output_tokens: Option<u32>,
    /// Whether the server says the model can call tools; `None` when it does
    /// not say.
    pub tools: Option<bool>,
}

/// A source that was asked and could not say.
#[derive(Clone, Debug, Serialize)]
pub struct SourceProblem {
    /// The driver id or `providers:` entry.
    pub source: String,
    /// What went wrong.
    pub problem: String,
}

/// What [`reachable_models`] found.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Reachable {
    /// Every usable model, local sources first.
    pub models: Vec<ReachableModel>,
    /// Every source that was asked and did not answer with a list.
    pub problems: Vec<SourceProblem>,
}

/// Which sources [`reachable_models`] asks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sources {
    /// Every source this user can reach: the local servers running on this
    /// host, the `providers:` entries, and every hosted provider with a
    /// stored key or a sign-in.
    #[default]
    User,
    /// The `providers:` entries alone: nothing is found on the host or in
    /// the user's key and sign-in stores, so what is listed depends only on
    /// the configuration given.
    Configured,
}

/// Ask every source of `scope` for its models.
pub async fn reachable_models(providers: &Providers, scope: Sources) -> Reachable {
    let found_here = scope == Sources::User;
    let mut sources: Vec<(String, ModelConfig, bool)> = Vec::new();
    for id in LOCAL_DRIVERS.into_iter().filter(|_| found_here) {
        let cfg = ModelConfig {
            provider: id.to_string(),
            name: String::new(),
            ..ModelConfig::default()
        };
        // Unconfigured local servers are only reported when they answer.
        sources.push((id.to_string(), cfg, false));
    }
    let mut aliases: Vec<&String> = providers.keys().collect();
    aliases.sort();
    for alias in aliases {
        sources.push((alias.clone(), providers[alias].to_model_config(""), true));
    }
    let keyed = if found_here {
        crate::sven_service::keyed_providers()
    } else {
        Vec::new()
    };
    for id in keyed {
        if !LOCAL_DRIVERS.contains(&id.as_str()) && registry::get_driver(&id).is_some() {
            let cfg = ModelConfig {
                provider: id.clone(),
                name: String::new(),
                ..ModelConfig::default()
            };
            sources.push((id, cfg, true));
        }
    }
    let asked = sources.into_iter().map(|(source, cfg, report)| async move {
        let listed = served_by(&cfg).await;
        (source, report, listed)
    });
    let mut found = Reachable::default();
    for (source, report, listed) in futures::future::join_all(asked).await {
        match listed {
            Ok(models) => found
                .models
                .extend(models.into_iter().map(|m| ReachableModel {
                    reference: format!("{source}/{}", m.id),
                    source: source.clone(),
                    id: m.id,
                    context_length: m.context_length,
                    max_output_tokens: m.max_output_tokens,
                    tools: m.tools,
                })),
            Err(problem) if report => found.problems.push(SourceProblem { source, problem }),
            Err(_) => {}
        }
    }
    found
}

/// The models the endpoint `cfg` names serves, asked with its key. Errors
/// say what a person needs to know: it did not answer, it refused the key,
/// or its models cannot be listed this way.
pub(crate) async fn served_by(cfg: &ModelConfig) -> Result<ServedModels, String> {
    // A provider sven has no record of is an OpenAI-protocol server.
    let listing = registry::get_driver(&cfg.provider).map_or(ModelListing::OpenAi, |d| d.listing);
    if listing == ModelListing::Unlisted {
        return Err(format!(
            "{} does not list its models this way",
            cfg.provider
        ));
    }
    let base =
        effective_base_url(cfg).ok_or_else(|| format!("{} has no base_url", cfg.provider))?;
    let local = is_local_endpoint(&base);
    let key = resolve_api_key(cfg);
    if !local && key.is_none() {
        return Err(format!(
            "no key for {}; store one with `sven auth set {}`",
            cfg.provider, cfg.provider
        ));
    }
    let url = format!("{}/models", base.trim_end_matches('/'));
    let mut req = crate::build_http_client().get(&url);
    if let Some(key) = &key {
        req = if listing == ModelListing::AnthropicKey {
            req.header("x-api-key", key)
                .header("anthropic-version", "2023-06-01")
        } else {
            req.bearer_auth(key)
        };
    }
    if local {
        // A local server either answers at once or is not running.
        return fetch_served_models(req, LOCAL_TIMEOUT)
            .await
            .filter(|m| !m.is_empty())
            .ok_or_else(|| format!("{} did not answer with a model list", shown(&base)));
    }
    let resp = req
        .timeout(HOSTED_TIMEOUT)
        .send()
        .await
        .map_err(|e| format!("{} did not answer ({e})", shown(&base)))?;
    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(format!(
            "{} refused the key (HTTP {})",
            cfg.provider,
            status.as_u16()
        ));
    }
    if !status.is_success() {
        return Err(format!(
            "{} answered HTTP {} to its model list",
            shown(&base),
            status.as_u16()
        ));
    }
    let body: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("{}: {e}", shown(&base)))?;
    parse_served_models(&body).ok_or_else(|| {
        format!(
            "{} answered something that is not a model list",
            shown(&base)
        )
    })
}

/// `url` without credentials, query or fragment, for showing to a person.
pub(crate) fn shown(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        Err(_) => "(not a URL)".to_string(),
    }
}

/// The served model `id`, when `models` has it.
pub(crate) fn find<'a>(models: &'a [ServedModel], id: &str) -> Option<&'a ServedModel> {
    models.iter().find(|m| m.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Configured` asks the `providers:` entries and nothing else: the
    /// local servers and stored keys of whoever runs it add no model and no
    /// problem.
    #[tokio::test]
    async fn configured_sources_are_the_providers_entries_alone() {
        // A port nothing listens on: the entry is asked and does not answer.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}/v1", closed.local_addr().unwrap());
        drop(closed);
        let providers: Providers = serde_yaml::from_str(&format!(
            "mine:\n  name: openai\n  base_url: {base_url}\n  api_key: k\n"
        ))
        .unwrap();

        let found = reachable_models(&providers, Sources::Configured).await;

        assert!(found.models.is_empty(), "{:?}", found.models);
        let asked: Vec<&str> = found.problems.iter().map(|p| p.source.as_str()).collect();
        assert_eq!(asked, ["mine"]);
    }

    /// Every driver is asked for its models the OpenAI way (`GET /models`,
    /// the key as a bearer token, Anthropic's in `x-api-key`) except those
    /// whose listing is another shape, which are not asked at all.
    #[tokio::test]
    async fn each_driver_is_asked_for_its_models_as_its_api_lists_them() {
        use std::sync::{Arc, Mutex};
        use sven_test_support::http::{Response, Server};
        type Headers = Vec<(String, String)>;
        let seen: Arc<Mutex<Vec<Headers>>> = Arc::default();
        let log = Arc::clone(&seen);
        let server = Server::start(move |request| {
            log.lock().unwrap().push(request.headers.clone());
            Response::json(200, r#"{"data":[{"id":"m"}]}"#)
        });
        let mut unlisted = Vec::new();
        for driver in registry::list_drivers() {
            seen.lock().unwrap().clear();
            let cfg = ModelConfig {
                provider: driver.id.to_string(),
                base_url: Some(format!("{}/v1", server.url())),
                api_key: Some("k".into()),
                ..ModelConfig::default()
            };
            match served_by(&cfg).await {
                Ok(models) => assert_eq!(models.len(), 1, "{}", driver.id),
                Err(e) if e.contains("does not list its models this way") => {
                    unlisted.push(driver.id);
                    continue;
                }
                Err(e) => panic!("{}: {e}", driver.id),
            }
            let headers = seen.lock().unwrap().pop().expect("one request");
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.as_str())
            };
            if driver.id == "anthropic" {
                assert_eq!(header("x-api-key"), Some("k"));
                assert_eq!(header("anthropic-version"), Some("2023-06-01"));
            } else {
                assert_eq!(header("authorization"), Some("Bearer k"), "{}", driver.id);
            }
        }
        unlisted.sort_unstable();
        assert_eq!(
            unlisted,
            ["aws", "azure", "cohere", "dbus", "google", "mock"]
        );
    }
}
