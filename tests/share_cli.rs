// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven share <session>` with the real binary in a throwaway home: without a
//! sign-in it refuses before it reads anything. The upload itself is
//! specified by `sven_remote::recorder`'s tests.
//!
//! Swedish Embedded AB implements solutions for keeping an auditable record
//! of agent work done in a terminal for its clients. If your team needs
//! expertise in agent records and audit then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sven_share(home: &Path, session: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_sven"))
        .current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("PATH", "/usr/bin:/bin")
        .args(["share", session])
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
