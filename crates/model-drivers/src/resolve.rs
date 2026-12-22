// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Turning a user-supplied model string (`--model`, `/model`, a `task`
//! sub-agent's model, a switch the agent asks for) into the
//! [`ModelConfig`] that [`crate::from_config`] constructs a provider from.
//!
//! Lives beside the factory rather than in `sven-model` because it is
//! configuration policy, not model vocabulary: it reads the user's provider
//! section (the active model and the named providers) and decides which
//! of its fields survive a provider change. It constructs no driver itself,
//! so resolving a model string never touches the network.

use crate::config::{ModelConfig, Providers};
use sven_model::{catalog, get_driver};

/// Resolves a user-supplied model string to a [`ModelConfig`].
///
/// Resolution happens in four ordered steps; the first one that succeeds wins:
///
/// 1. **Named provider** - if the prefix of `override_str` matches a key in
///    `config.providers`, use that named config (optionally overriding the
///    model name with the suffix after `/`).
/// 2. **Served-model lookup `provider/name`** - when `override_str` contains
///    `/` and the prefix is a known driver, look up `(provider, name)` among
///    the models that provider's endpoint has served.  A fresh `ModelConfig`
///    is built from the entry; credentials are inherited only when the
///    resolved provider matches `config.model.provider`.
/// 3. **Served-model lookup by bare model name** - when `override_str` has no
///    `/` and is not a known provider id, search every provider's served
///    models for that name alone (provider is inferred from the entry).
/// 4. **Fallback** - call [`resolve_model_cfg`] with `config.model` as the
///    base, which handles bare provider ids, and any model no endpoint has
///    been seen to serve: `provider/name` is kept as written.
pub struct ModelResolver<'a> {
    model: &'a ModelConfig,
    providers: &'a Providers,
    override_str: &'a str,
}

impl<'a> ModelResolver<'a> {
    /// Resolves `override_str` against the active `model` and the named
    /// `providers`.
    pub fn new(model: &'a ModelConfig, providers: &'a Providers, override_str: &'a str) -> Self {
        Self {
            model,
            providers,
            override_str,
        }
    }

    /// Run all four resolution steps in priority order.
    pub fn resolve(self) -> ModelConfig {
        let (provider_key, model_suffix) = self.parse_override();
        if let Some(cfg) = self.try_named_provider(provider_key, model_suffix) {
            return cfg;
        }
        let cfg = self
            .try_catalog_by_provider_name(provider_key, model_suffix)
            .or_else(|| self.try_catalog_by_bare_model_name(provider_key, model_suffix))
            .unwrap_or_else(|| self.fallback());
        self.with_entry_key(cfg)
    }

    /// A driver reached by its own id (`openrouter/<model>`) at its own
    /// endpoint uses the key of a `providers:` entry for that same driver and
    /// endpoint when nothing else gives it one: the key was written down
    /// once, for the provider, not for one model.
    fn with_entry_key(&self, mut cfg: ModelConfig) -> ModelConfig {
        if cfg.api_key.is_some()
            || cfg.api_key_file.is_some()
            || crate::api_key::resolve_api_key(&cfg).is_some()
        {
            return cfg;
        }
        let same_endpoint = self
            .providers
            .iter()
            .filter(|(_, e)| {
                e.name == cfg.provider
                    && e.base_url == cfg.base_url
                    && (e.api_key.is_some() || e.api_key_file.is_some())
            })
            .min_by(|a, b| a.0.cmp(b.0));
        if let Some((_, entry)) = same_endpoint {
            cfg.api_key = entry.api_key.clone();
            cfg.api_key_file = entry.api_key_file.clone();
        }
        cfg
    }

    /// Step 0 (pre-processing): split `override_str` at the first `/`.
    fn parse_override(&self) -> (&str, Option<&str>) {
        if let Some((p, m)) = self.override_str.split_once('/') {
            (p, Some(m))
        } else {
            (self.override_str, None)
        }
    }

    /// Step 1: check `config.providers` for a named custom provider.
    fn try_named_provider(
        &self,
        provider_key: &str,
        model_suffix: Option<&str>,
    ) -> Option<ModelConfig> {
        let entry = self.providers.get(provider_key)?;
        // When no model suffix is given, keep the current model name from the
        // active config so that `--model my_ollama` switches the provider endpoint
        // without changing the model name.
        let model_name = model_suffix.unwrap_or(&self.model.name);
        Some(entry.to_model_config(model_name))
    }

    /// Step 2: served-model lookup by `provider/name` when the provider is a
    /// known driver.
    fn try_catalog_by_provider_name(
        &self,
        provider_key: &str,
        model_suffix: Option<&str>,
    ) -> Option<ModelConfig> {
        let model_name = model_suffix?;
        get_driver(provider_key)?;
        let entry = catalog::lookup(provider_key, model_name)?;
        Some(self.catalog_entry_to_config(&entry))
    }

    /// Step 3: served-model lookup by bare model name (no `/`, not a provider
    /// id).
    fn try_catalog_by_bare_model_name(
        &self,
        provider_key: &str,
        model_suffix: Option<&str>,
    ) -> Option<ModelConfig> {
        if model_suffix.is_some() || get_driver(provider_key).is_some() {
            return None;
        }
        let entry = catalog::lookup_by_model_name(self.override_str)?;
        Some(self.catalog_entry_to_config(&entry))
    }

    /// Step 4: fall back to [`resolve_model_cfg`] with `config.model` as base.
    fn fallback(&self) -> ModelConfig {
        resolve_model_cfg(self.model, self.override_str)
    }

    /// Convert a served-model entry to a [`ModelConfig`], inheriting credentials
    /// from `config.model` when the provider matches.
    fn catalog_entry_to_config(&self, entry: &catalog::ModelCatalogEntry) -> ModelConfig {
        let mut cfg = ModelConfig {
            provider: entry.provider.clone(),
            name: entry.id.clone(),
            ..ModelConfig::default()
        };
        if cfg.provider == self.model.provider {
            cfg.api_key = self.model.api_key.clone();
            cfg.api_key_file = self.model.api_key_file.clone();
        }
        cfg
    }
}

// ── Model-config resolution ───────────────────────────────────────────────────

/// Build a [`ModelConfig`] by applying `override_str` on top of `base`.
///
/// The override string may be:
/// - `"provider/model"` → sets both provider and name (e.g. `"anthropic/claude-opus-4-5"`)
/// - bare registered provider id (e.g. `"groq"`, `"ollama"`) → changes provider, keeps model name
/// - bare model name (no `/`, not a known provider id) → changes model name, keeps provider
///
/// When the provider changes, every field that describes the *old*
/// provider/model's capacity or wire quirks is cleared - see the comment
/// below for the full list and why each one is provider-specific.
pub fn resolve_model_cfg(base: &ModelConfig, override_str: &str) -> ModelConfig {
    let mut cfg = base.clone();
    let provider_changed;
    if let Some((provider, model)) = override_str.split_once('/') {
        provider_changed = provider != base.provider;
        cfg.provider = provider.to_string();
        cfg.name = model.to_string();
    } else if get_driver(override_str).is_some() {
        // Bare provider id - change provider, keep the current model name.
        provider_changed = override_str != base.provider;
        cfg.provider = override_str.to_string();
    } else {
        cfg.name = override_str.to_string();
        provider_changed = false;
    }
    // When the provider changes, everything inherited from `base` that
    // describes the *old* provider/model belongs to it, not the new one -
    // clear all of it so the new provider starts from a clean slate (its
    // registry defaults / live probe / catalog entry), rather than silently
    // wearing the old provider's capacity limits and wire quirks:
    //
    // - `api_key`/`api_key_file`/`base_url`: resolve_api_key() falls through
    //   to the new provider's registry default env var and from_config()
    //   uses the new provider's canonical endpoint instead of the old one.
    //   Example: config.model has base_url="http://koala:8000/v1" (local
    //   GGUF) and the user runs `--model openai/gpt-5.5`; without clearing
    //   base_url the openai provider would hit the local server instead of
    //   api.openai.com.
    // - `max_tokens`/`max_output_tokens`/`max_input_tokens`: these are a
    //   specific model's measured/configured capacity (e.g. a tiny local
    //   model's 1024-token window). Carrying them into an unrelated provider
    //   makes `effective_input_budget` reject requests using a context
    //   window and output reservation that belong to a different model
    //   entirely - confirmed in practice: `--model brain/Qwen/Qwen3-0.6B`
    //   inherited a `sven`-provider config's `max_tokens: 1024,
    //   max_output_tokens: 1024` verbatim, rejecting a 1-token prompt with
    //   "budget of 0 tokens" for a model that was never actually configured
    //   that way.
    // - `driver_options`: provider-specific extra request-body fields (e.g.
    //   `chat_template_kwargs`) that a different provider's server may not
    //   understand or may interpret differently.
    // - `azure_resource`/`azure_deployment`/`azure_api_version`/`aws_region`:
    //   meaningless (or actively wrong) outside their own provider.
    if provider_changed {
        cfg.api_key = None;
        cfg.api_key_file = None;
        cfg.base_url = None;
        cfg.max_tokens = None;
        cfg.max_output_tokens = None;
        cfg.max_input_tokens = None;
        cfg.driver_options = serde_json::Value::Null;
        cfg.enable_thinking = None;
        cfg.azure_resource = None;
        cfg.azure_deployment = None;
        cfg.azure_api_version = None;
        cfg.aws_region = None;
    }
    cfg
}

/// Resolve a [`ModelConfig`] using `override_str`, checking
/// `config.providers` for named custom providers first.
///
/// If the prefix of `override_str` (the part before an optional `/`) matches
/// a key in `config.providers`, that named config is used as the base and
/// only the model name portion is optionally overridden.
///
/// Otherwise the call falls back to [`resolve_model_cfg`] with
/// `config.model` as the base, supporting the same `"provider/name"` /
/// bare-provider / bare-name syntax.
///
/// # Example
/// ```yaml
/// providers:
///   my_ollama:
///     provider: openai   # openai-compatible endpoint
///     base_url: http://localhost:11434/v1
///     name: llama3.2
/// ```
/// `--model my_ollama` uses the whole named config;
/// `--model my_ollama/codellama` overrides just the model name.
/// Thin wrapper around [`ModelResolver`] for backwards-compatible call sites.
///
/// Prefer `ModelResolver::new(model, providers, override_str).resolve()` for
/// new code.
#[must_use]
pub fn resolve_model_from_config(
    model: &ModelConfig,
    providers: &Providers,
    override_str: &str,
) -> ModelConfig {
    ModelResolver::new(model, providers, override_str).resolve()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelParams, ProviderEntry};

    /// The provider section the resolver reads.
    #[derive(Default)]
    struct Config {
        model: ModelConfig,
        providers: Providers,
    }

    /// Make the endpoints of `openai` and `anthropic` serve the models these
    /// tests resolve, as a listing would have recorded them.
    fn seed_served_models() {
        catalog::cache_seed(
            [
                ("openai", "gpt-4o"),
                ("openai", "gpt-4o-mini"),
                ("anthropic", "claude-opus-4-6"),
            ]
            .map(|(provider, id)| catalog::ModelCatalogEntry::bare(provider, id)),
        );
    }

    // ── resolve_model_cfg ─────────────────────────────────────────────────────

    fn openai_base() -> ModelConfig {
        ModelConfig {
            provider: "openai".into(),
            name: "gpt-4o".into(),
            api_key_file: Some("OPENAI_API_KEY".into()),
            ..ModelConfig::default()
        }
    }

    #[test]
    fn resolve_slash_separated_sets_provider_and_name() {
        let cfg = resolve_model_cfg(&openai_base(), "anthropic/claude-opus-4-5");
        assert_eq!(cfg.provider, "anthropic");
        assert_eq!(cfg.name, "claude-opus-4-5");
    }

    #[test]
    fn resolve_slash_separated_clears_api_key_on_provider_change() {
        let cfg = resolve_model_cfg(&openai_base(), "anthropic/claude-opus-4-5");
        assert!(
            cfg.api_key_file.is_none(),
            "key env must be cleared when provider changes"
        );
        assert!(cfg.api_key.is_none());
    }

    #[test]
    fn resolve_bare_model_name_keeps_provider() {
        let cfg = resolve_model_cfg(&openai_base(), "gpt-4o-mini");
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "gpt-4o-mini");
        assert_eq!(
            cfg.api_key_file.as_deref(),
            Some("OPENAI_API_KEY"),
            "key env must be preserved when provider does not change"
        );
    }

    #[test]
    fn resolve_bare_provider_id_changes_provider_and_clears_key() {
        let cfg = resolve_model_cfg(&openai_base(), "anthropic");
        assert_eq!(cfg.provider, "anthropic");
        assert!(cfg.api_key_file.is_none());
    }

    #[test]
    fn resolve_same_provider_bare_id_keeps_key() {
        let cfg = resolve_model_cfg(&openai_base(), "openai");
        assert_eq!(cfg.provider, "openai");
        assert_eq!(
            cfg.api_key_file.as_deref(),
            Some("OPENAI_API_KEY"),
            "key env must not be cleared when provider is unchanged"
        );
    }

    /// Regression test: `--model brain/Qwen/Qwen3-0.6B` against a config
    /// whose `model:` section actually described a different local server
    /// (provider "sven", 1024-token capacity) inherited that server's
    /// max_tokens/max_output_tokens/driver_options verbatim, making the
    /// client-side budget gate reject a 1-token prompt with "budget of 0
    /// tokens" for a model that was never configured that way at all.
    fn local_server_base() -> ModelConfig {
        ModelConfig {
            provider: "sven".into(),
            name: "Qwen/Qwen3-0.6B".into(),
            base_url: Some("http://127.0.0.1:8788/v1".into()),
            max_tokens: Some(1024),
            max_output_tokens: Some(1024),
            max_input_tokens: Some(512),
            driver_options: serde_json::json!({"chat_template_kwargs": {"enable_thinking": false}}),
            azure_resource: Some("leftover".into()),
            aws_region: Some("leftover".into()),
            ..ModelConfig::default()
        }
    }

    #[test]
    fn resolve_slash_separated_clears_capacity_and_driver_options_on_provider_change() {
        let cfg = resolve_model_cfg(&local_server_base(), "brain/Qwen/Qwen3-0.6B");
        assert_eq!(cfg.provider, "brain");
        assert_eq!(
            cfg.max_tokens, None,
            "a different provider's context window must not carry over"
        );
        assert_eq!(cfg.max_output_tokens, None);
        assert_eq!(cfg.max_input_tokens, None);
        assert!(
            cfg.driver_options.is_null(),
            "a different provider's extra request fields must not carry over"
        );
        assert_eq!(cfg.azure_resource, None);
        assert_eq!(cfg.aws_region, None);
        // base_url clearing was already covered above; capacity/driver_options
        // is the new part of this regression test.
        assert_eq!(cfg.base_url, None);
    }

    #[test]
    fn resolve_same_provider_keeps_capacity_and_driver_options() {
        let cfg = resolve_model_cfg(&local_server_base(), "sven/some-other-model");
        assert_eq!(cfg.provider, "sven");
        assert_eq!(
            cfg.max_tokens,
            Some(1024),
            "capacity settings for the SAME provider must be preserved"
        );
        assert_eq!(cfg.max_output_tokens, Some(1024));
        assert!(!cfg.driver_options.is_null());
    }

    // ── resolve_model_from_config ─────────────────────────────────────────────

    fn config_with_named_provider() -> Config {
        use std::collections::HashMap;
        let mut providers = HashMap::new();
        let mut entry = ProviderEntry {
            name: "openai".into(),
            base_url: Some("http://localhost:11434/v1".into()),
            api_key: Some("ollama".into()),
            ..ProviderEntry::default()
        };
        entry
            .models
            .insert("llama3.2".into(), ModelParams::default());
        providers.insert("my_ollama".into(), entry);
        Config {
            model: ModelConfig {
                provider: "openai".into(),
                name: "llama3.2".into(),
                ..ModelConfig::default()
            },
            providers,
        }
    }

    #[test]
    fn resolve_from_config_named_provider_used_as_base() {
        let config = config_with_named_provider();
        let cfg = resolve_model_from_config(&config.model, &config.providers, "my_ollama");
        assert_eq!(cfg.provider, "openai");
        // No model suffix → uses config.model.name as fallback
        assert_eq!(cfg.name, "llama3.2");
        assert_eq!(cfg.base_url.as_deref(), Some("http://localhost:11434/v1"));
    }

    #[test]
    fn resolve_from_config_named_provider_with_model_override() {
        let config = config_with_named_provider();
        let cfg =
            resolve_model_from_config(&config.model, &config.providers, "my_ollama/codellama");
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "codellama");
        assert_eq!(
            cfg.base_url.as_deref(),
            Some("http://localhost:11434/v1"),
            "base_url from named provider must be kept"
        );
    }

    #[test]
    fn resolve_from_config_falls_back_to_standard_resolution() {
        let config = config_with_named_provider();
        // "anthropic/claude-opus-4-5" is not a named provider
        let cfg = resolve_model_from_config(
            &config.model,
            &config.providers,
            "anthropic/claude-opus-4-5",
        );
        assert_eq!(cfg.provider, "anthropic");
        assert_eq!(cfg.name, "claude-opus-4-5");
    }

    #[test]
    fn resolve_from_config_bare_model_name_uses_config_model_as_base() {
        let config = config_with_named_provider(); // default model = openai/gpt-4o
        let cfg = resolve_model_from_config(&config.model, &config.providers, "gpt-4o-mini");
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "gpt-4o-mini");
    }

    /// Regression test: when the base config has a custom `base_url` (e.g. a
    /// local LLM endpoint) and the user overrides with a bare catalog model
    /// name (e.g. `gpt-4o`), the custom base_url must NOT be inherited.
    /// The resolved config should use the catalog's provider defaults.
    #[test]
    fn catalog_model_override_does_not_inherit_custom_base_url() {
        seed_served_models();
        use std::collections::HashMap;
        let config = Config {
            model: ModelConfig {
                provider: "openai".into(),
                name: "Qweb3-14B-Q8_0.gguf".into(),
                base_url: Some("https://my-local-llm.example.com/v1".into()),
                ..ModelConfig::default()
            },
            providers: HashMap::new(),
        };

        let cfg = resolve_model_from_config(&config.model, &config.providers, "gpt-4o");
        assert_eq!(
            cfg.provider, "openai",
            "provider must be openai (from catalog)"
        );
        assert_eq!(cfg.name, "gpt-4o", "model name must be gpt-4o");
        assert!(
            cfg.base_url.is_none(),
            "custom base_url must NOT be inherited when switching to a catalog model: {:?}",
            cfg.base_url
        );
    }

    /// Regression: fallback path (model no endpoint served) must also clear base_url.
    ///
    /// Example: config.model has `provider: sven, base_url: http://koala:8000/v1`
    /// and the user runs `--model openai/model-nobody-served`.  No endpoint served
    /// it, so resolution falls to `resolve_model_cfg` (step 4).  The
    /// custom base_url must not bleed over to the openai provider.
    #[test]
    fn fallback_path_does_not_inherit_custom_base_url_on_provider_change() {
        use std::collections::HashMap;
        let config = Config {
            model: ModelConfig {
                provider: "sven".into(),
                name: "Qwen3.5-35B-A3B-Q4_0.gguf".into(),
                base_url: Some("http://koala:8000/v1".into()),
                ..ModelConfig::default()
            },
            providers: HashMap::new(),
        };

        // No endpoint served this model, so resolution falls to
        // resolve_model_cfg which previously leaked base_url.
        let cfg = resolve_model_from_config(
            &config.model,
            &config.providers,
            "openai/model-nobody-served",
        );
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "model-nobody-served");
        assert!(
            cfg.base_url.is_none(),
            "koala base_url must NOT bleed into openai provider via fallback path: {:?}",
            cfg.base_url
        );
    }

    /// Regression: selecting "openai/gpt-4o" (slash form) while config.model
    /// has a local endpoint must NOT inherit the custom base_url.
    #[test]
    fn catalog_model_slash_form_does_not_inherit_custom_base_url() {
        seed_served_models();
        use std::collections::HashMap;
        let config = Config {
            model: ModelConfig {
                provider: "openai".into(),
                name: "llama3.2".into(),
                base_url: Some("http://localhost:11434/v1".into()),
                ..ModelConfig::default()
            },
            providers: HashMap::new(),
        };

        // The completion list shows "openai/gpt-4o"; selecting it must produce
        // a clean config pointing at the real OpenAI endpoint.
        let cfg = resolve_model_from_config(&config.model, &config.providers, "openai/gpt-4o");
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "gpt-4o");
        assert!(
            cfg.base_url.is_none(),
            "local Ollama base_url must NOT be inherited when switching to a catalog model \
             via 'provider/model' form: {:?}",
            cfg.base_url
        );
    }

    /// When the user overrides with a catalog model from a *different* provider
    /// (e.g. `claude-opus-4-6` while config has openai), the provider changes
    /// and credentials are not inherited.
    #[test]
    fn catalog_model_different_provider_clears_credentials() {
        seed_served_models();
        use std::collections::HashMap;
        let config = Config {
            model: ModelConfig {
                provider: "openai".into(),
                name: "gpt-4o".into(),
                api_key: Some("sk-openai-secret".into()),
                ..ModelConfig::default()
            },
            providers: HashMap::new(),
        };

        let cfg = resolve_model_from_config(&config.model, &config.providers, "claude-opus-4-6");
        assert_eq!(cfg.provider, "anthropic");
        assert_eq!(cfg.name, "claude-opus-4-6");
        assert!(
            cfg.api_key.is_none(),
            "OpenAI api_key must not leak to anthropic config"
        );
    }

    // ── ModelResolver per-step unit tests ─────────────────────────────────────

    fn make_config(provider: &str, model: &str) -> Config {
        use std::collections::HashMap;
        Config {
            model: ModelConfig {
                provider: provider.into(),
                name: model.into(),
                ..ModelConfig::default()
            },
            providers: HashMap::new(),
        }
    }

    fn make_config_with_named(
        base_provider: &str,
        base_model: &str,
        alias: &str,
        entry: ProviderEntry,
    ) -> Config {
        let mut config = make_config(base_provider, base_model);
        config.providers.insert(alias.into(), entry);
        config
    }

    // ── Step 1: named provider ─────────────────────────────────────────────────

    /// Step 1: a named provider alias resolves to its stored config.
    #[test]
    fn step1_named_provider_used_as_base() {
        let entry = ProviderEntry {
            name: "openai".into(),
            base_url: Some("http://localhost:11434/v1".into()),
            ..ProviderEntry::default()
        };
        // Base config model name is "gpt-4o"; no suffix → fallback to that.
        let config = make_config_with_named("openai", "gpt-4o", "my_ollama", entry);
        let cfg = ModelResolver::new(&config.model, &config.providers, "my_ollama").resolve();
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "gpt-4o"); // falls back to config.model.name
        assert_eq!(cfg.base_url.as_deref(), Some("http://localhost:11434/v1"));
    }

    /// Step 1: `alias/model` form overrides the model name inside the named config.
    #[test]
    fn step1_named_provider_with_model_suffix() {
        let entry = ProviderEntry {
            name: "openai".into(),
            base_url: Some("http://localhost:11434/v1".into()),
            ..ProviderEntry::default()
        };
        let config = make_config_with_named("openai", "gpt-4o", "my_ollama", entry);
        let cfg =
            ModelResolver::new(&config.model, &config.providers, "my_ollama/codellama").resolve();
        assert_eq!(cfg.name, "codellama");
        assert_eq!(
            cfg.base_url.as_deref(),
            Some("http://localhost:11434/v1"),
            "base_url from named provider preserved with model suffix"
        );
    }

    /// Step 1 skip: an unknown prefix falls through to later steps.
    #[test]
    fn step1_unknown_prefix_falls_through() {
        let config = make_config("openai", "gpt-4o");
        // "anthropic" is not in config.providers, so step 1 is skipped.
        // The call should still succeed via catalog or fallback.
        let cfg = ModelResolver::new(
            &config.model,
            &config.providers,
            "anthropic/claude-opus-4-5",
        )
        .resolve();
        assert_eq!(cfg.provider, "anthropic");
    }

    // ── Step 2: catalog lookup by provider/name ────────────────────────────────

    /// Step 2: `provider/name` form resolves via catalog when provider is a known driver.
    #[test]
    fn step2_slash_form_resolves_via_catalog() {
        seed_served_models();
        let config = make_config("anthropic", "claude-opus-4-5");
        let cfg = ModelResolver::new(&config.model, &config.providers, "openai/gpt-4o").resolve();
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "gpt-4o");
        assert!(
            cfg.base_url.is_none(),
            "catalog model must not inherit custom base_url"
        );
    }

    /// Step 2: unknown provider in `provider/name` form bypasses catalog (step 2) and falls through.
    #[test]
    fn step2_unknown_provider_slash_form_falls_through_to_fallback() {
        let config = make_config("openai", "gpt-4o");
        // "mylocal/some-model" - "mylocal" is not a known driver.
        let cfg =
            ModelResolver::new(&config.model, &config.providers, "mylocal/some-model").resolve();
        // Falls through to step 4 (resolve_model_cfg) which splits at "/" directly.
        assert_eq!(cfg.provider, "mylocal");
        assert_eq!(cfg.name, "some-model");
    }

    /// Step 2: credentials are inherited when the catalog model uses the same provider as config.
    #[test]
    fn step2_inherits_credentials_when_same_provider() {
        seed_served_models();
        let mut config = make_config("openai", "gpt-4o");
        config.model.api_key = Some("sk-mykey".into());
        // openai/gpt-4o-mini - same provider, should inherit api_key.
        let cfg =
            ModelResolver::new(&config.model, &config.providers, "openai/gpt-4o-mini").resolve();
        assert_eq!(cfg.provider, "openai");
        assert_eq!(
            cfg.api_key.as_deref(),
            Some("sk-mykey"),
            "api_key must be inherited for same-provider catalog model"
        );
    }

    // ── Step 3: catalog lookup by bare model name ──────────────────────────────

    /// Step 3: a bare model name (not a provider id) resolves to the provider
    /// that served it.
    #[test]
    fn step3_bare_model_name_resolves_to_the_provider_that_served_it() {
        catalog::cache_seed([catalog::ModelCatalogEntry::bare(
            "openai",
            "step3-served-model",
        )]);
        let config = make_config("anthropic", "claude-opus-4-5");
        let cfg =
            ModelResolver::new(&config.model, &config.providers, "step3-served-model").resolve();
        assert_eq!(cfg.provider, "openai");
        assert_eq!(cfg.name, "step3-served-model");
    }

    /// Step 3: a bare model name no endpoint served keeps the active provider.
    #[test]
    fn step3_bare_model_name_nobody_served_keeps_the_active_provider() {
        let config = make_config("anthropic", "claude-opus-4-5");
        let cfg =
            ModelResolver::new(&config.model, &config.providers, "step3-unserved-model").resolve();
        assert_eq!(cfg.provider, "anthropic");
        assert_eq!(cfg.name, "step3-unserved-model");
    }

    /// Step 3 skip: a bare known provider id (e.g. "groq") skips step 3 and falls to step 4.
    #[test]
    fn step3_bare_provider_id_skips_catalog_model_lookup() {
        let config = make_config("openai", "gpt-4o");
        // "groq" is a provider id, not a model name → step 3 is skipped.
        let cfg = ModelResolver::new(&config.model, &config.providers, "groq").resolve();
        // Fallback (step 4): provider becomes groq, model name unchanged.
        assert_eq!(cfg.provider, "groq");
    }

    // ── Step 4: fallback ───────────────────────────────────────────────────────

    /// Step 4: a bare provider id with no catalog entry changes the provider.
    #[test]
    fn step4_fallback_bare_provider_changes_provider() {
        let config = make_config("openai", "gpt-4o");
        let cfg = ModelResolver::new(&config.model, &config.providers, "groq").resolve();
        assert_eq!(cfg.provider, "groq");
    }

    /// Step 4: `provider/model` for an unknown provider sets both fields directly.
    #[test]
    fn step4_fallback_unknown_provider_slash_name_sets_both() {
        let config = make_config("openai", "gpt-4o");
        let cfg = ModelResolver::new(
            &config.model,
            &config.providers,
            "myprovider/mycustom-model",
        )
        .resolve();
        assert_eq!(cfg.provider, "myprovider");
        assert_eq!(cfg.name, "mycustom-model");
    }

    /// RTE-011: `-M sven/via/koala/<vendor>/<model>` splits at the first `/`
    /// only, so the provider is sven and the model id is the whole qualified
    /// `via/koala/<vendor>/<model>`, whether or not a listing has served it.
    #[test]
    fn a_provider_qualified_id_keeps_everything_after_the_driver() {
        let id = "via/koala/qwen/qwen4-35b-a3b";
        let config = make_config("openai", "gpt-4o");
        let asked = format!("sven/{id}");

        let cfg = ModelResolver::new(&config.model, &config.providers, &asked).resolve();
        assert_eq!((cfg.provider.as_str(), cfg.name.as_str()), ("sven", id));

        catalog::cache_seed([catalog::ModelCatalogEntry::bare("sven", id)]);
        let cfg = ModelResolver::new(&config.model, &config.providers, &asked).resolve();
        assert_eq!((cfg.provider.as_str(), cfg.name.as_str()), ("sven", id));
    }

    /// A key written once in a `providers:` entry serves the same driver
    /// reached by its own id: `-M openrouter/<model>` finds the key of an
    /// `or: {name: openrouter, api_key: ...}` entry. An entry for another
    /// endpoint lends nothing.
    #[test]
    fn a_driver_reached_by_its_id_uses_the_key_of_its_entry() {
        // Resolution reads the user's configuration directory and stored
        // keys: an empty one, so a machine with a key stored for openrouter
        // (`sven auth set`) does not answer before the entry.
        let config_home = tempfile::tempdir().unwrap();
        crate::with_config_dir(config_home.path(), the_entry_key_reaches_its_driver);
    }

    fn the_entry_key_reaches_its_driver() {
        let model = ModelConfig::default();
        let mut providers = Providers::new();
        providers.insert(
            "or".into(),
            crate::config::ProviderEntry {
                name: "openrouter".into(),
                api_key: Some("sk-or-entry".into()),
                ..Default::default()
            },
        );
        providers.insert(
            "proxy".into(),
            crate::config::ProviderEntry {
                name: "openai".into(),
                base_url: Some("http://proxy.example/v1".into()),
                api_key: Some("sk-proxy".into()),
                ..Default::default()
            },
        );
        let cfg = ModelResolver::new(&model, &providers, "openrouter/z-ai/glm-5.3-flash").resolve();
        assert_eq!(cfg.provider, "openrouter");
        assert_eq!(cfg.api_key.as_deref(), Some("sk-or-entry"));
        let cfg = ModelResolver::new(&model, &providers, "openai/gpt-5.2").resolve();
        assert_ne!(
            cfg.api_key.as_deref(),
            Some("sk-proxy"),
            "the proxy entry's key is for another endpoint"
        );
    }
}
