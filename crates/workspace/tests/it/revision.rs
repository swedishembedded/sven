// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent sessions that say which revision of a
// codebase they worked on, for its clients. If your team needs expertise in
// agent trajectories as evaluation and training data then you can procure our
// services by sending an email to info@swedishembedded.com.
//! Spec: a workspace's revision is its repository's HEAD and whether the
//! working tree differs from it; a directory outside a repository has none.

use std::path::Path;
use std::process::Command;

use sven_workspace::workspace_revision;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn a_revision_is_the_head_commit_and_whether_the_tree_differs_from_it() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(workspace_revision(tmp.path()), None, "not a repository");
    git(tmp.path(), &["init", "-q"]);
    assert_eq!(workspace_revision(tmp.path()), None, "no commit yet");
    std::fs::write(tmp.path().join("f"), "x").unwrap();
    git(tmp.path(), &["add", "f"]);
    git(tmp.path(), &["commit", "-q", "-m", "c"]);

    let clean = workspace_revision(tmp.path()).expect("a revision");
    assert_eq!(clean.head, git(tmp.path(), &["rev-parse", "HEAD"]));
    assert!(!clean.dirty);

    std::fs::write(tmp.path().join("f"), "y").unwrap();
    let edited = workspace_revision(tmp.path()).expect("a revision");
    assert_eq!(edited.head, clean.head);
    assert!(edited.dirty, "a changed file");

    git(tmp.path(), &["checkout", "-q", "f"]);
    std::fs::write(tmp.path().join("new"), "z").unwrap();
    assert!(
        workspace_revision(tmp.path()).expect("a revision").dirty,
        "an untracked file"
    );
}
