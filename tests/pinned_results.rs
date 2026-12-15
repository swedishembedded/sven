// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for replaying agent trajectories
// with controlled faults injected, for its clients. If your team needs
// expertise in counterfactual agent evaluation then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec: a continuation that reruns the loaded trajectory's tool calls
//! (`--rerun-toolcalls`) takes `--pinned-results FILE`, a supplied result per
//! recorded call id. A pinned call is not run; the model reads the supplied
//! result as that call's result, exactly as it would read an executed one,
//! and the trajectory marks it `extra.sven.pinned`. A pin naming a call the
//! loaded history did not make is refused before any call runs.
//!
//! The runs use the scripted mock model, so no real model is involved.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

const INJECTED: &str = "No space left on device (os error 28)";

struct Recorded {
    dir: tempfile::TempDir,
    trace: PathBuf,
    first: PathBuf,
    second: PathBuf,
}

fn sven(dir: &Path, requests: &Path) -> Command {
    let first = dir.join("first.txt");
    let second = dir.join("second.txt");
    let responses = dir.join("responses.yaml");
    std::fs::write(
        &responses,
        format!(
            "request_log: {log}\n\
             responses:\n\
             \x20 - match_type: contains\n\
             \x20   pattern: make the files\n\
             \x20   tool_calls:\n\
             \x20     - id: tc-first\n\
             \x20       tool: write_file\n\
             \x20       args: {{path: {first}, text: one, append: false}}\n\
             \x20     - id: tc-second\n\
             \x20       tool: write_file\n\
             \x20       args: {{path: {second}, text: two, append: false}}\n\
             \x20   after_tool_reply: made\n\
             \x20 - match_type: default\n\
             \x20   reply: done\n",
            log = requests.display(),
            first = first.display(),
            second = second.display(),
        ),
    )
    .unwrap();
    let config = dir.join("config.yaml");
    std::fs::write(
        &config,
        format!(
            "model:\n  provider: mock\n  name: mock\n  mock_responses_file: {}\n",
            responses.display()
        ),
    )
    .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_sven"));
    cmd.current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("TMPDIR", dir)
        .env_remove("SVEN_MODEL")
        .env_remove("SVEN_MOCK_RESPONSES")
        .arg("--config")
        .arg(config)
        .arg("--headless");
    cmd
}

fn succeeded(out: &Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// A recorded session whose one agent step wrote two files, both of which
/// are then removed, so a rerun of either call shows as its file again.
fn recorded_session() -> Recorded {
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("recorded.atif.json");
    succeeded(
        &sven(dir.path(), &dir.path().join("recorded.requests.jsonl"))
            .arg("--output-trace")
            .arg(&trace)
            .arg("make the files")
            .output()
            .unwrap(),
    );
    let first = dir.path().join("first.txt");
    let second = dir.path().join("second.txt");
    assert!(
        first.exists() && second.exists(),
        "the recorded run wrote both files"
    );
    std::fs::remove_file(&first).unwrap();
    std::fs::remove_file(&second).unwrap();
    Recorded {
        dir,
        trace,
        first,
        second,
    }
}

/// The observation entry recording the result of `call_id`.
fn result_of<'a>(trace: &'a Value, call_id: &str) -> &'a Value {
    trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|step| step["observation"]["results"].as_array())
        .flatten()
        .find(|entry| entry["source_call_id"] == call_id)
        .unwrap_or_else(|| panic!("no result of {call_id} in {trace:#}"))
}

#[test]
fn a_pinned_call_is_not_run_and_its_supplied_failure_is_the_result() {
    let recorded = recorded_session();
    let dir = recorded.dir.path();
    let pins = dir.join("pins.json");
    std::fs::write(
        &pins,
        serde_json::json!([{"call_id": "tc-second", "content": INJECTED, "is_error": true}])
            .to_string(),
    )
    .unwrap();
    let log = dir.join("continued.requests.jsonl");
    let continued = dir.join("continued.atif.json");

    succeeded(
        &sven(dir, &log)
            .arg("--load-trace")
            .arg(&recorded.trace)
            .arg("--rerun-toolcalls")
            .arg("--pinned-results")
            .arg(&pins)
            .arg("--output-trace")
            .arg(&continued)
            .arg("go on")
            .output()
            .unwrap(),
    );

    assert!(recorded.first.exists(), "the unpinned call ran again");
    assert!(!recorded.second.exists(), "the pinned call ran");

    // The continuation's request carries the pinned failure as the result
    // of the pinned call, rendered as an executed failure is.
    let request = std::fs::read_to_string(&log).unwrap();
    let request: Value = serde_json::from_str(request.lines().last().unwrap()).unwrap();
    let rendered = request.to_string();
    assert!(
        rendered.contains(&format!("error: {INJECTED}")),
        "the model did not read the pinned failure: {request:#}"
    );

    let trace = read_json(&continued);
    let pinned = result_of(&trace, "tc-second");
    assert_eq!(pinned["content"], format!("error: {INJECTED}"));
    assert_eq!(pinned["extra"]["sven"]["pinned"], true);
    let executed = result_of(&trace, "tc-first");
    assert!(
        executed["extra"]["sven"]["pinned"].is_null(),
        "an executed result is marked pinned: {executed:#}"
    );
}

#[test]
fn a_pin_naming_a_call_the_history_did_not_make_is_refused() {
    let recorded = recorded_session();
    let dir = recorded.dir.path();
    let pins = dir.join("pins.json");
    std::fs::write(
        &pins,
        serde_json::json!([{"call_id": "tc-never", "content": INJECTED, "is_error": true}])
            .to_string(),
    )
    .unwrap();

    let out = sven(dir, &dir.join("refused.requests.jsonl"))
        .arg("--load-trace")
        .arg(&recorded.trace)
        .arg("--rerun-toolcalls")
        .arg("--pinned-results")
        .arg(&pins)
        .arg("go on")
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("tc-never"), "{stderr}");
    assert!(
        !recorded.first.exists() && !recorded.second.exists(),
        "a call ran before the pins were refused"
    );
}
