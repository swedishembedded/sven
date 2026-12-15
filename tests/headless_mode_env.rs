// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `SVEN_MODE` names a mode as `--mode` does: `research`, `plan` or `agent`.
//! Any other word (the removed `chat` and `sdlc` included) is refused with a
//! message naming the modes there are, before a model is called, instead of
//! running as an agent.
//!
//! The mode restricts tools exactly as `--mode` does: under `plan` or
//! `research` a scripted write attempt is refused by the kernel and the file
//! never appears; `--mode` wins over `SVEN_MODE`.
//!
//! The runs use the scripted mock model, so no real model is involved.
//!
//! Swedish Embedded AB implements solutions for configuring coding agents
//! from the environment of a pipeline for its clients. If your team needs
//! expertise in unattended agent runs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::Path;
use std::process::{Command, Output};

/// A run of `prompt` with `SVEN_MODE=mode` and `args` on the command line.
fn run(dir: &Path, mode: &str, prompt: &str, args: &[&str]) -> Output {
    let responses = dir.join("responses.yaml");
    std::fs::write(
        &responses,
        format!(
            "responses:\n  - match_type: equals\n    pattern: \"ping\"\n    reply: \"pong\"\n  \
             - match_type: equals\n    pattern: \"write the probe\"\n    tool_calls:\n      \
             - id: tc-write\n        tool: write_file\n        args:\n          path: {}\n          \
             text: written\n          append: false\n    after_tool_reply: \"done\"\n",
            probe(dir).display()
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
    Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_RUNTIME_DIR", dir)
        .env("TMPDIR", dir)
        .env_remove("SVEN_MODEL")
        .env_remove("SVEN_MOCK_RESPONSES")
        .env("SVEN_MODE", mode)
        .arg("--config")
        .arg(config)
        .args(args)
        .args(["--headless", prompt])
        .output()
        .unwrap()
}

fn sven(dir: &Path, mode: &str) -> Output {
    run(dir, mode, "ping", &[])
}

/// The file the scripted model tries to write.
fn probe(dir: &Path) -> std::path::PathBuf {
    dir.join("probe.txt")
}

#[test]
fn a_mode_that_is_not_one_is_refused_naming_the_modes() {
    for refused in ["chat", "sdlc", "no-such-mode", "Agent"] {
        let dir = tempfile::tempdir().unwrap();
        let out = sven(dir.path(), refused);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{refused:?}: {err}");
        assert!(err.contains("SVEN_MODE"), "{refused:?}: {err}");
        for kept in ["research", "plan", "agent"] {
            assert!(err.contains(kept), "{refused:?}: {err}");
        }
        assert!(
            out.stdout.is_empty(),
            "{refused:?}: the model was never called"
        );
    }
}

#[test]
fn a_mode_that_is_one_runs() {
    for mode in ["research", "plan", "agent"] {
        let dir = tempfile::tempdir().unwrap();
        let out = sven(dir.path(), mode);
        assert!(out.status.success(), "{mode}");
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("pong"),
            "{mode}"
        );
    }
}

#[test]
fn plan_and_research_refuse_a_write_as_the_flag_does() {
    for mode in ["plan", "research"] {
        let dir = tempfile::tempdir().unwrap();
        let out = run(dir.path(), mode, "write the probe", &[]);
        assert!(out.status.success(), "{mode}");
        assert!(!probe(dir.path()).exists(), "SVEN_MODE={mode} wrote a file");
    }
}

#[test]
fn agent_mode_performs_the_same_write() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), "agent", "write the probe", &[]);
    assert_eq!(
        std::fs::read_to_string(probe(dir.path())).unwrap(),
        "written"
    );
}

#[test]
fn the_flag_wins_over_the_environment() {
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), "plan", "write the probe", &["--mode", "agent"]);
    assert!(probe(dir.path()).exists());
    let dir = tempfile::tempdir().unwrap();
    run(dir.path(), "agent", "write the probe", &["--mode", "plan"]);
    assert!(!probe(dir.path()).exists());
}
