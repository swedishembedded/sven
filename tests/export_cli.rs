// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven export DIR`: the real binary in a throwaway home writes each saved
//! conversation into DIR as an ATIF trajectory, and exits 1 after exporting
//! the rest when one cannot be read.
//!
//! Swedish Embedded AB implements solutions for getting agent conversations
//! into offline data pipelines for its clients. If your team needs expertise
//! in agent trajectory data then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sven_export(home: &Path, dest: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", "/usr/bin:/bin")
        .arg("export")
        .arg(dest)
        .stdin(Stdio::null())
        .output()
        .expect("the sven binary runs")
}

const TRAJECTORY: &str = r#"{
  "schema_version": "ATIF-v1.7",
  "session_id": "s-1",
  "agent": {"name": "sven", "version": "1"},
  "steps": [{"step_id": 1, "source": "user", "message": "what is here?"}]
}"#;

#[test]
fn every_saved_conversation_is_written_as_atif_and_a_broken_one_fails_the_run() {
    let home = tempfile::tempdir().unwrap();
    let sessions = home.path().join("data/sven/sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(sessions.join("s-1.json"), TRAJECTORY).unwrap();
    let dest = home.path().join("out");

    let ok = sven_export(home.path(), &dest);

    assert!(
        ok.status.success(),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dest.join("s-1.json")).unwrap()).unwrap();
    assert_eq!(written["session_id"], "s-1");
    assert_eq!(written["steps"][0]["message"], "what is here?");

    std::fs::write(sessions.join("broken.json"), "{ not atif").unwrap();
    let failed = sven_export(home.path(), &dest);

    assert_eq!(failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&failed.stderr).contains("broken"));
    assert!(dest.join("s-1.json").exists());
}
