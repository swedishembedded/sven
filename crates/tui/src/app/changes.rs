// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements review of what coding agents change for its
// clients. If your team needs expertise in reviewable agent work then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What the changes view (`views/changes.rs`, SL-SPEC-004 TUI-20 to
//! TUI-22) reads from the workspace, off the drawing task: each changed
//! file's lines added and removed and its diff by hunk, from the
//! workspace's git, and the digest of the version a person reviewed. The
//! person's editor runs here too. Nothing here pushes, merges or commits.

use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

#[cfg(test)]
pub(crate) use crate::ui::changes_view::ChangesState;
pub(crate) use crate::ui::changes_view::{FileDiff, Hunk};

/// `@@ -a,b +c,d @@` → (c, d).
fn new_range(header: &str) -> Option<(usize, usize)> {
    let plus = header.split_whitespace().find(|t| t.starts_with('+'))?;
    let mut parts = plus[1..].splitn(2, ',');
    let start = parts.next()?.parse().ok()?;
    let len = parts.next().map_or(Some(1), |n| n.parse().ok())?;
    Some((start, len))
}

/// The hunks of a unified diff and the lines it adds and removes.
pub(crate) fn parse_diff(diff: &str) -> (Vec<Hunk>, usize, usize) {
    let (mut hunks, mut added, mut removed) = (Vec::<Hunk>::new(), 0, 0);
    for line in diff.lines() {
        if line.starts_with("@@") {
            let (start, len) = new_range(line).unwrap_or((1, 0));
            hunks.push(Hunk {
                start,
                len,
                lines: vec![line.to_string()],
            });
            continue;
        }
        let Some(hunk) = hunks.last_mut() else {
            continue; // the file headers before the first hunk
        };
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
        hunk.lines.push(line.to_string());
    }
    (hunks, added, removed)
}

fn git(root: &Path, args: &[&str]) -> Option<(bool, String)> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    Some((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// The diff of `path` against the last commit; a file git does not track
/// is all added. Outside a repository there is nothing to compare with.
pub(crate) fn diff_of(root: &Path, path: &str) -> Result<String, String> {
    let Some((true, _)) = git(root, &["rev-parse", "--is-inside-work-tree"]) else {
        return Err("not in a git repository: no diff to show".into());
    };
    let tracked = git(root, &["ls-files", "--error-unmatch", "--", path]).is_some_and(|(ok, _)| ok);
    let args: &[&str] = if tracked {
        &["diff", "--no-color", "--no-ext-diff", "HEAD", "--", path]
    } else if root.join(path).exists() {
        // `--no-index` exits 1 when the files differ, which is the answer.
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-index",
            "--",
            "/dev/null",
            path,
        ]
    } else {
        return Err("the file is gone".into());
    };
    git(root, args)
        .map(|(_, out)| out)
        .ok_or_else(|| "git could not be run".into())
}

/// The SHA-256 of the file's bytes, lowercase hex, when it can be read.
pub(crate) fn sha256_of(root: &Path, path: &str) -> Option<String> {
    let bytes = std::fs::read(root.join(path)).ok()?;
    Some(
        Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// The changed `files` with their diffs under `root`. It runs `git`: call
/// it off the drawing task.
pub(crate) fn load(files: Vec<sven_interaction::ChangedFile>, root: &Path) -> Vec<FileDiff> {
    files
        .into_iter()
        .map(|f| {
            let path = f
                .path
                .strip_prefix(&format!("{}/", root.display()))
                .map_or(f.path.clone(), str::to_string);
            let (hunks, added, removed, note) = match diff_of(root, &path) {
                Ok(diff) if diff.trim().is_empty() => (
                    Vec::new(),
                    0,
                    0,
                    Some("no difference from the last commit".to_string()),
                ),
                Ok(diff) => {
                    let (h, a, r) = parse_diff(&diff);
                    (h, a, r, None)
                }
                Err(why) => (Vec::new(), 0, 0, Some(why)),
            };
            FileDiff {
                path,
                added,
                removed,
                reviewed: f.reviewed,
                hunks,
                note,
            }
        })
        .collect()
}

/// The editor the person chose: `$VISUAL`, then `$EDITOR`, then `vi`; a
/// value with arguments (`code --wait`) keeps them.
fn editor_command() -> Vec<String> {
    // The editor convention every terminal program follows, so these two
    // stay environment reads rather than sven options.
    let set = |v: Result<String, std::env::VarError>| v.ok().filter(|e| !e.trim().is_empty());
    let chosen = set(std::env::var("VISUAL"))
        .or_else(|| set(std::env::var("EDITOR")))
        .unwrap_or_else(|| "vi".to_string());
    chosen.split_whitespace().map(str::to_string).collect()
}

/// Opens `path` at `line` in the person's editor, which gets the terminal
/// until it exits: the alternate screen and raw mode are left first, and
/// the caller recovers them (`needs_terminal_recover`).
pub(crate) fn run_editor(path: &Path, line: usize) -> std::io::Result<()> {
    use crossterm::{execute, terminal};
    let mut command = editor_command();
    let program = command.remove(0);
    let _ = terminal::disable_raw_mode();
    let _ = execute!(std::io::stdout(), terminal::LeaveAlternateScreen);
    let status = Command::new(program)
        .args(command)
        .arg(format!("+{line}"))
        .arg(path)
        .status();
    let _ = execute!(std::io::stdout(), terminal::EnterAlternateScreen);
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(std::io::Error::other(format!("the editor exited with {s}"))),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,2 +1,3 @@\n one\n-two\n+2\n+three\n@@ -10 +11 @@ fn x\n-old\n+new\n";

    /// TUI-20: a diff is read by hunk, each with the lines of the new file
    /// it covers, and the lines added and removed are counted.
    #[test]
    fn a_diff_is_read_by_hunk() {
        let (hunks, added, removed) = parse_diff(DIFF);
        assert_eq!((added, removed), (3, 2));
        assert_eq!(hunks.len(), 2);
        assert_eq!((hunks[0].start, hunks[0].len), (1, 3));
        assert_eq!((hunks[1].start, hunks[1].len), (11, 1));
        assert_eq!(hunks[1].lines, ["@@ -10 +11 @@ fn x", "-old", "+new"]);
    }

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    /// TUI-20: a tracked file is compared with the last commit, a new file
    /// is all added, and outside a repository the view says why there is no
    /// diff.
    #[test]
    fn diffs_come_from_the_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sh(root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        sh(root, &["add", "a.txt"]);
        sh(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join("a.txt"), "one\n2\n").unwrap();
        std::fs::write(root.join("new.txt"), "x\ny\n").unwrap();

        let (_, added, removed) = parse_diff(&diff_of(root, "a.txt").unwrap());
        assert_eq!((added, removed), (1, 1));
        let (hunks, added, removed) = parse_diff(&diff_of(root, "new.txt").unwrap());
        assert_eq!((added, removed, hunks[0].start), (2, 0, 1));
        assert!(diff_of(root, "gone.txt").is_err());

        let outside = tempfile::tempdir().unwrap();
        assert!(diff_of(outside.path(), "a.txt")
            .unwrap_err()
            .contains("not in a git repository"));
    }

    /// TUI-20, TUI-21: the view lists the file the agent wrote with its
    /// diff; a comment names the hunk's lines in the input box, and marking
    /// it reviewed asks the session to record it in the journal.
    #[tokio::test]
    async fn the_view_comments_on_a_hunk_and_marks_a_file_reviewed() {
        use crate::app::App;
        use crate::keys::Action;
        use sven_frontend::agent::AgentRequest;
        use sven_machines::AgentEvent;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        sh(root, &["init", "-q"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        sh(root, &["add", "a.txt"]);
        sh(root, &["commit", "-q", "-m", "first"]);
        std::fs::write(root.join("a.txt"), "one\n2\nthree\n").unwrap();

        let (mut app, mut rx) = App::for_testing();
        let sid = app.sessions.active_id.clone();
        app.handle_agent_event(
            sid.clone(),
            AgentEvent::ToolCallStarted(sven_vocab::ToolCall {
                id: "c1".into(),
                name: "edit_file".into(),
                args: serde_json::json!({ "path": "a.txt", "diff": "..." }),
            }),
        )
        .await;
        app.handle_agent_event(
            sid,
            AgentEvent::ToolCallFinished {
                call_id: "c1".into(),
                tool_name: "edit_file".into(),
                output: "edited".into(),
                is_error: false,
                images: Vec::new(),
                artifacts: Vec::new(),
            },
        )
        .await;

        app.workdir = root.to_path_buf();
        app.dispatch_action(Action::OpenChanges).await;
        app.settle_background().await;
        let files = |app: &mut App| {
            let id = app.tab.find("changes").expect("the changes view shows");
            app.with_pane(id, |v, cx| v.title(cx))
                .expect("its pane")
                .state
        };
        assert_eq!(
            files(&mut app),
            "1 file",
            "the diff is read off the drawing task"
        );
        let screen = app.screen_text(100, 20);
        assert!(screen.contains("+1 -1"), "{screen}");

        app.view_action(Action::ChangesMarkReviewed).await;
        app.settle_background().await;
        match rx.recv().await {
            Some(AgentRequest::MarkReviewed { path, sha256 }) => {
                assert_eq!(path, "a.txt");
                assert_eq!(sha256.map(|s| s.len()), Some(64));
            }
            other => panic!("no request to record the review: {other:?}"),
        }
        let snapshot = app.active_snapshot().unwrap();
        assert!(sven_interaction::changed_files(snapshot)[0].reviewed);

        app.view_action(Action::ChangesComment).await;
        assert!(
            app.view_named("changes").is_none(),
            "a comment is written in the input box"
        );
        assert!(app.chat_has_focus(), "the input box of the chat has focus");
        assert_eq!(app.input.buffer, "About a.txt lines 1-3: ");
    }
}
