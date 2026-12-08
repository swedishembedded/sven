// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven doctor provider`: the real binary against a loopback model server.
//!
//! Every test runs with a tempdir as its working directory, a throwaway
//! HOME, configuration and runtime directory and nothing else in its
//! environment, so only the config file each test writes decides what is
//! checked. The specs: a served
//! model that can call tools is ready; a server that is down, a model it does
//! not serve and a missing key each fail with what to change and a non-zero
//! exit; `--json` is pure JSON.
//!
//! Swedish Embedded AB implements agent setups that explain what is wrong
//! before the first request for its clients. If your team needs expertise in
//! making LLM provider configuration diagnosable then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;
use sven_test_support::http::{unused_addr, Response, Server};

/// A loopback server whose `/v1/models` answers with `models`; anything else is
/// a 404. Lives as long as the returned server does.
fn serve(models: Value) -> (Server, String) {
    let server = Server::start(move |request| {
        if request.request_line().starts_with("GET /v1/models") {
            Response::json(200, &models)
        } else {
            Response::json(404, "{}")
        }
    });
    let base = format!("{}/v1", server.url());
    (server, base)
}

/// A base URL nothing listens on.
fn dead() -> String {
    format!("http://{}/v1", unused_addr())
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sven-doctor-provider-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    /// `sven --config <yaml> doctor provider --json`.
    fn doctor(&self, model_yaml: &str) -> Output {
        let config: &Path = &self.0.join("config.yaml");
        std::fs::write(config, model_yaml).unwrap();
        Command::new(env!("CARGO_BIN_EXE_sven"))
            .current_dir(&self.0)
            .env_clear()
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", &self.0)
            .env("XDG_RUNTIME_DIR", &self.0)
            .args(["--config"])
            .arg(config)
            .args(["doctor", "provider", "--json"])
            .output()
            .expect("the sven binary runs")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn report(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is pure JSON ({e}): {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn verdict(report: &Value, name: &str) -> String {
    report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == name)
        .unwrap_or_else(|| panic!("no check {name} in {report}"))["verdict"]
        .as_str()
        .unwrap()
        .to_string()
}

fn local_model(base: &str, name: &str) -> String {
    format!("model:\n  provider: ollama\n  name: {name}\n  base_url: {base}\n")
}

#[test]
fn a_served_model_that_can_call_tools_is_ready() {
    let (_server, base) = serve(
        serde_json::json!({"object": "list", "data": [{"id": "resident", "capabilities": ["chat", "tools"]}]}),
    );
    let scratch = Scratch::new("ready");
    let out = scratch.doctor(&local_model(&base, "resident"));
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report = report(&out);
    assert_eq!(verdict(&report, "endpoint"), "ok");
    assert_eq!(verdict(&report, "model"), "ok");
    assert_eq!(verdict(&report, "tools"), "ok");
}

#[test]
fn a_server_that_is_down_fails_the_endpoint_check_and_exits_non_zero() {
    let scratch = Scratch::new("down");
    let out = scratch.doctor(&local_model(&dead(), "m"));
    assert_ne!(out.status.code(), Some(0));
    let report = report(&out);
    assert_eq!(verdict(&report, "endpoint"), "fail");
}

#[test]
fn a_model_the_server_does_not_serve_is_named_with_what_it_does_serve() {
    let (_server, base) = serve(serde_json::json!({"object": "list", "data": [{"id": "other"}]}));
    let scratch = Scratch::new("unserved");
    let out = scratch.doctor(&local_model(&base, "wanted"));
    assert_ne!(out.status.code(), Some(0));
    let report = report(&out);
    let model = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "model")
        .unwrap();
    assert_eq!(model["verdict"], "fail");
    let detail = model["detail"].as_str().unwrap();
    assert!(
        detail.contains("wanted") && detail.contains("other"),
        "{detail}"
    );
}

#[test]
fn a_key_file_that_does_not_exist_fails_the_provider_check_without_any_network() {
    let scratch = Scratch::new("nokey");
    let out = scratch.doctor("model:\n  provider: anthropic\n  name: claude-sonnet-4-6\n  api_key_file: /nonexistent/sven-doctor-key\n");
    assert_ne!(out.status.code(), Some(0));
    let report = report(&out);
    assert_eq!(verdict(&report, "provider"), "fail");
    assert!(report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["name"] != "endpoint"));
}
