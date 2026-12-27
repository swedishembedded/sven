// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Sharing with the real binary in a throwaway home: `sven share <session>`
//! and a headless run with `--share` both refuse without a sign-in before
//! anything runs, and `--share` cannot be combined with `--local`. Signed in,
//! a headless run with `--share` keeps its conversation on the server: its
//! journal reaches it under the run's session, with the origin headless and
//! the labels it was given.
//!
//! Swedish Embedded AB implements solutions for keeping an auditable record
//! of agent work done in a terminal for its clients. If your team needs
//! expertise in agent records and audit then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

/// A request the scripted server took: method, path, body.
type Seen = (String, String, Vec<u8>);

fn sven_share(home: &Path, session: &str) -> Output {
    sven(home, &["share", session])
}

fn sven(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", "/usr/bin:/bin")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("the sven binary runs")
}

#[test]
fn sharing_needs_a_sign_in() {
    let home = tempfile::tempdir().unwrap();

    let unsigned = sven_share(home.path(), "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10");

    assert!(!unsigned.status.success());
    assert!(String::from_utf8_lossy(&unsigned.stderr).contains("not signed in"));
}

#[test]
fn a_shared_headless_run_needs_a_sign_in_and_is_not_also_local() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".sven.yaml"),
        "model:\n  provider: mock\n  name: mock\n",
    )
    .unwrap();

    let unsigned = sven(home.path(), &["--headless", "--share", "say hello"]);
    let both = sven(
        home.path(),
        &["--headless", "--share", "--local", "say hello"],
    );

    assert!(!unsigned.status.success());
    assert!(
        String::from_utf8_lossy(&unsigned.stderr).contains("sven auth login"),
        "{}",
        String::from_utf8_lossy(&unsigned.stderr)
    );
    assert!(!both.status.success());
    assert!(String::from_utf8_lossy(&both.stderr).contains("cannot be used with"));
}

/// A headless run on the mock model, signed in to a scripted server: the
/// run's conversation is started there with the origin headless, and its
/// journal (the person's words and the answer) is uploaded before it exits.
#[test]
fn a_shared_headless_run_is_kept_on_the_server() {
    use sven_test_support::http::{Response, Server};

    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let held = Arc::clone(&seen);
    let entries: Arc<Mutex<u64>> = Arc::default();
    let server = Server::start(move |request| {
        held.lock().unwrap().push((
            request.method.clone(),
            request.path.clone(),
            request.body.clone(),
        ));
        let path = request.path.split('?').next().unwrap().to_string();
        match (request.method.as_str(), path.as_str()) {
            ("POST", "/api/environment") => Response::new(200)
                .body(r#"{"environment_id":"0b7f0a4e-58c4-4b8b-9b56-3c3f6e2a4d01"}"#),
            ("POST", "/api/conversations") => {
                let new: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                Response::new(201).body(
                    serde_json::json!({"id": new["id"], "created_at": "2026-12-26T00:00:00Z"})
                        .to_string(),
                )
            }
            ("GET", "/api/journal") => Response::new(200).body(
                serde_json::json!({"head": *entries.lock().unwrap(), "entries": []}).to_string(),
            ),
            ("POST", "/api/journal") => {
                let batch: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                let list = batch["entries"].as_array().unwrap();
                let mut head = entries.lock().unwrap();
                *head = list.last().and_then(|e| e["seq"].as_u64()).unwrap_or(*head);
                let receipt = serde_json::json!({"conversation": list[0]["conversation"], "head": *head, "accepted": list.len()});
                Response::new(200).body(serde_json::json!({"conversations": [receipt]}).to_string())
            }
            _ => Response::new(204),
        }
    });
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("config/sven")).unwrap();
    std::fs::write(
        home.path().join("config/sven/remote.yaml"),
        format!(
            "server: {url}\ncontrol_url: {url}/api\nopenai_base_url: {url}/v1\ntoken: computer-key\nworkspace_id: 6f1b7a52-0a56-4a7e-9a39-7c1c7a2f9d10\nworkspace_name: box\naccount: Acme AB\n",
            url = server.url()
        ),
    )
    .unwrap();
    let mock = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mock_responses.yaml"
    );

    let output = Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("PATH", "/usr/bin:/bin")
        .env("SVEN_MOCK_RESPONSES", mock)
        .args([
            "--headless",
            "--share",
            "--label",
            "nightly",
            "--model",
            "mock",
            "hello",
        ])
        .stdin(Stdio::null())
        .output()
        .expect("the sven binary runs");

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let seen = seen.lock().unwrap();
    let (_, _, body) = seen
        .iter()
        .find(|(m, p, _)| m == "POST" && p.starts_with("/api/conversations"))
        .expect("the conversation is started");
    let new: serde_json::Value = serde_json::from_slice(body).unwrap();
    assert_eq!(new["origin"], "headless");
    assert_eq!(new["labels"], serde_json::json!(["nightly"]));
    let uploaded: Vec<serde_json::Value> = seen
        .iter()
        .filter(|(m, p, _)| m == "POST" && p.starts_with("/api/journal"))
        .flat_map(|(_, _, body)| {
            serde_json::from_slice::<serde_json::Value>(body).unwrap()["entries"]
                .as_array()
                .unwrap()
                .clone()
        })
        .collect();
    let said: Vec<&str> = uploaded
        .iter()
        .filter_map(|e| e["body"]["content"]["text"].as_str())
        .collect();
    assert!(
        said.contains(&"hello") && said.contains(&"hello from sven mock agent"),
        "uploaded: {said:?}"
    );
}
