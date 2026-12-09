// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The model providers a configuration describes: the one place that decides
//! which build asks the model's server first.
//!
//! A provider that a session runs on, or that decides something about the
//! model a session runs (what an attachment may be), is [`probed`]: built as
//! the session's own is. [`unprobed`] is for what cannot wait for a server: a
//! model chosen inside a running turn, which is resolved synchronously, a
//! check that a configuration builds at all, and the short side requests a
//! session makes beside its turns.

use std::sync::Arc;

use sven_model::ModelProvider;
use sven_model_drivers::ModelConfig;

use crate::Config;

/// The provider `config` describes, as a session runs it.
///
/// `from_config_probed` asks the live server what it serves: an empty model
/// name on a local server becomes the served model, an unconfigured or
/// signed-in start settles on what answers, and a hand-written `max_tokens`
/// is clamped to the window the server really has, so a prompt the server
/// would reject is never built. Every probe is bounded and best-effort.
pub async fn probed(config: &ModelConfig) -> anyhow::Result<Arc<dyn ModelProvider>> {
    Ok(Arc::from(
        sven_model_drivers::from_config_probed(config).await?,
    ))
}

/// The provider `config` describes, built without asking its server: an
/// empty model name stays empty and a local server's window is not learned.
pub fn unprobed(config: &ModelConfig) -> anyhow::Result<Arc<dyn ModelProvider>> {
    Ok(Arc::from(sven_model_drivers::from_config(config)?))
}

/// The model `spec` names in `config` (see [`Config::resolve_model`]) and its
/// provider, built [`unprobed`]: a model chosen inside a running turn.
pub fn for_spec(
    config: &Config,
    spec: &str,
) -> anyhow::Result<(ModelConfig, Arc<dyn ModelProvider>)> {
    let model = config.resolve_model(spec);
    let provider = unprobed(&model)?;
    Ok((model, provider))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_test_support::http::{Response, Server};

    fn local_server(serves: &'static str) -> Server {
        Server::start(move |request| {
            if request.path.starts_with("/v1/models") {
                Response::json(
                    200,
                    format!(r#"{{"object":"list","data":[{{"id":"{serves}"}}]}}"#),
                )
            } else {
                Response::json(404, "{}")
            }
        })
    }

    fn local(server: &Server, name: &str) -> ModelConfig {
        ModelConfig {
            provider: "ollama".into(),
            name: name.into(),
            base_url: Some(format!("{}/v1", server.url())),
            ..ModelConfig::default()
        }
    }

    fn named(provider: &dyn ModelProvider) -> String {
        format!("{}/{}", provider.name(), provider.model_name())
    }

    /// What each build makes of a local server's configuration: a named
    /// model is the same either way; only a probed build learns the model the
    /// server serves when none is named.
    #[tokio::test]
    async fn which_build_asks_the_server() {
        let server = local_server("served");
        for (config, by_probe, without) in [
            (local(&server, "mine"), "ollama/mine", "ollama/mine"),
            (local(&server, ""), "ollama/served", "ollama/"),
        ] {
            let probed = probed(&config).await.expect("a probed build");
            let unprobed = unprobed(&config).expect("an unprobed build");
            assert_eq!(
                (named(&*probed), named(&*unprobed)),
                (by_probe.to_string(), without.to_string()),
                "{config:?}"
            );
        }
    }

    /// A model named inside a turn resolves against the active model.
    #[test]
    fn a_spec_resolves_against_the_configuration() {
        let server = local_server("served");
        let config = Config {
            model: local(&server, "base"),
            ..Config::default()
        };
        let (model, provider) = for_spec(&config, "other").expect("builds");
        assert_eq!(model.name, "other");
        assert_eq!(named(&*provider), "ollama/other");
    }
}
