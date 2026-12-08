// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for local model serving for its
// clients. If your team needs expertise in self-hosted LLM infrastructure then
// you can procure our services by sending an email to info@swedishembedded.com.
//! A loopback model server the integration tests talk to.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use sven_model_drivers::ModelConfig;
use sven_test_support::http::Response;

/// Point the user's configuration directory at a fresh temporary one for the
/// rest of this test process, so a listing that records what a server serves
/// writes its cache there and never into the real home of whoever runs the
/// tests. Idempotent.
pub fn isolate_model_cache() {
    static CONFIG_HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let dir = CONFIG_HOME.get_or_init(|| tempfile::tempdir().unwrap());
    // SAFETY: only ever sets the one value, before any listing in this process
    // reads it; the tests of this process share that value.
    unsafe { std::env::set_var("XDG_CONFIG_HOME", dir.path()) };
}

/// A loopback model server whose `/models` answer can be changed while it
/// runs. `/props` is absent (404) and chat completions are rejected with a
/// context-overflow error, like a server whose window is smaller than the
/// prompt.
pub struct Server {
    pub base_url: String,
    models: Arc<Mutex<String>>,
    _http: sven_test_support::http::Server,
}

impl Server {
    pub async fn start(models: serde_json::Value) -> Self {
        let models = Arc::new(Mutex::new(models.to_string()));
        let served = Arc::clone(&models);
        let http = sven_test_support::http::Server::start(move |request| {
            if request.method == "GET" && request.path.starts_with("/v1/models") {
                Response::json(200, served.lock().unwrap().clone())
            } else if request.method == "POST" && request.path.starts_with("/v1/chat/completions") {
                Response::json(
                    400,
                    r#"{"error":{"message":"request exceeds the available context size (n_ctx = 1024)"}}"#,
                )
            } else {
                Response::json(404, "{}")
            }
        });
        Self {
            base_url: format!("{}/v1", http.url()),
            models,
            _http: http,
        }
    }

    pub fn serve(&self, models: serde_json::Value) {
        *self.models.lock().unwrap() = models.to_string();
    }

    pub fn config(&self, name: &str) -> ModelConfig {
        ModelConfig {
            provider: "ollama".into(),
            name: name.into(),
            base_url: Some(self.base_url.clone()),
            ..ModelConfig::default()
        }
    }
}

/// The JSON a request carried; `null` when its body was not JSON.
pub fn json_body(request: &sven_test_support::http::Request) -> serde_json::Value {
    serde_json::from_slice(&request.body).unwrap_or(serde_json::Value::Null)
}

/// An SSE body of one `data:` frame per event, then `[DONE]`.
pub fn sse_body(events: &[&str]) -> String {
    let mut body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    body.push_str("data: [DONE]\n\n");
    body
}

/// A server answering its first request with the first of `routes`, its
/// second with the second, and so on, each as a JSON body.
pub fn json_sequence(routes: Vec<(u16, String)>) -> sven_test_support::http::Server {
    sven_test_support::http::Server::sequence(
        routes
            .into_iter()
            .map(|(status, body)| sven_test_support::http::Response::json(status, body))
            .collect(),
    )
}

/// The body of a streamed chat completion that says `content` and ends.
pub fn chat_reply(content: &str) -> String {
    let delta = serde_json::json!({"choices": [{"delta": {"content": content}}]});
    format!("data: {delta}\n\ndata: [DONE]\n\n")
}

pub fn list(entries: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({"object": "list", "data": entries})
}
