// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting a server act on a
// customer's computer without reaching beyond the project for its clients.
// If your team needs expertise in kernel-enforced sandboxing then you can
// procure our services by sending an email to info@swedishembedded.com.
//! Spec (ADR 0008): `sven rc` on a person's computer confines its whole
//! process with Landlock before it serves anything, unless the person passes
//! `--unconfined`; the paths it may reach besides the working directory are
//! named on the command line, and a named path that is not a directory is
//! refused. What the confinement lets through is pinned by
//! `sven_remote::sandbox::folder`'s tests; here, that the command applies it.

#![cfg(target_os = "linux")]

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn sven(root: &Path, project: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sven"));
    command
        .arg("--state-root")
        .arg(root)
        .args(["rc", "--working-dir"])
        .arg(project)
        .args(args)
        .stdin(Stdio::null());
    command
}

fn run(root: &Path, project: &Path, args: &[&str]) -> Output {
    sven(root, project, args).output().unwrap()
}

#[test]
fn a_folder_host_confines_itself_unless_the_person_opts_out_and_says_which() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let project_dir = project.path().canonicalize().unwrap();
    let said = |args: &[&str]| {
        let output = run(root.path(), project.path(), args);
        // Not signed in: it stops there, after saying how it runs.
        assert!(!output.status.success());
        String::from_utf8_lossy(&output.stdout).into_owned()
    };

    let confined = said(&[]);
    assert!(
        confined.contains(&format!("Confined to {}", project_dir.display())),
        "a host is confined by default: {confined}"
    );
    let unconfined = said(&["--unconfined"]);
    assert!(
        unconfined.contains("Not confined (--unconfined)"),
        "an unconfined host says so: {unconfined}"
    );
    assert!(!unconfined.contains("Confined to"), "{unconfined}");
}

#[test]
fn a_path_the_person_names_must_be_a_directory_and_needs_the_confinement() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let missing = project.path().join("missing");
    let missing = missing.to_str().unwrap();

    let refused = run(root.path(), project.path(), &["--allow-path", missing]);
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains(missing), "the path is named: {stderr}");

    let conflicting = run(
        root.path(),
        project.path(),
        &[
            "--unconfined",
            "--allow-read",
            project.path().to_str().unwrap(),
        ],
    );
    assert_eq!(conflicting.status.code(), Some(2), "a usage error");
}

/// Confined, a host reads its sign-in before the confinement: one that is
/// not signed in says so, rather than failing to read the file.
#[test]
fn a_confined_host_reads_its_sign_in_before_it_is_confined() {
    let root = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let sign_in = root.path().join("config/sven/remote.yaml");
    std::fs::create_dir_all(sign_in.parent().unwrap()).unwrap();
    std::fs::write(&sign_in, "not: [a sign-in").unwrap();
    let output = run(root.path(), project.path(), &[]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("Permission denied") && !stderr.contains("permission denied"),
        "the sign-in was read after the confinement: {stderr}"
    );
    assert!(stderr.contains("remote.yaml"), "{stderr}");
}
