// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Git context collection: branch, commit, remote URL, dirty-file count.

use std::path::Path;
use std::time::Duration;

// ─── Git context ──────────────────────────────────────────────────────────────

/// Maximum bytes read from a single git sub-command output.
const GIT_OUTPUT_LIMIT: usize = 4 * 1024;

/// Per-command timeout for git sub-processes.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Live state of the git repository at the project root.
#[derive(Debug, Default, Clone)]
pub struct GitContext {
    pub branch: Option<String>,
    /// Short (7-char) commit hash.
    pub commit: Option<String>,
    pub remote_url: Option<String>,
    /// Number of changed / untracked files reported by `git status --porcelain`.
    pub dirty_count: usize,
}

/// Collect git metadata from the repository at `project_root` by running git
/// sub-processes with a per-command timeout.
///
/// Returns a default (empty) `GitContext` if git is not available, the
/// directory is not a repository, or the commands time out.
pub fn collect_git_context(project_root: &Path) -> GitContext {
    let branch = run_git_timed(&["rev-parse", "--abbrev-ref", "HEAD"], project_root);
    let commit = run_git_timed(&["rev-parse", "--short", "HEAD"], project_root);
    let remote_url = run_git_timed(&["remote", "get-url", "origin"], project_root);
    let dirty_count = run_git_timed(&["status", "--porcelain"], project_root)
        .map(|s| s.lines().count())
        .unwrap_or(0);

    GitContext {
        branch,
        commit,
        remote_url,
        dirty_count,
    }
}

/// Run a git command in `dir` with a hard timeout.
///
/// Exposed as `pub(crate)` so that sub-modules (e.g. `knowledge`) can reuse
/// it without duplicating the timeout logic.
pub(crate) fn run_git_timed_pub(args: &[&str], dir: &Path) -> Option<String> {
    run_git_timed(args, dir)
}

/// The revision a workspace's contents are at, from a bounded source: the
/// commit its repository's `HEAD` names and whether the working tree differs
/// from it (any change `git status` reports, untracked files included).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceRevision {
    /// The full id of the commit `HEAD` names.
    pub head: String,
    /// The working tree has changes `head` does not hold, so `head` alone does
    /// not say what it held.
    pub dirty: bool,
}

/// The revision of the git working tree holding `dir`, or `None` when `dir`
/// is not in one, the repository has no commit, or git cannot answer within
/// its timeout. Each git command is bounded by [`GIT_TIMEOUT`] and its output
/// by [`GIT_OUTPUT_LIMIT`]; the repository's file-system monitor hook is not
/// run. Never guessed: a status that cannot be read gives no revision.
#[must_use]
pub fn workspace_revision(dir: &Path) -> Option<WorkspaceRevision> {
    let head = run_git_timed(&["rev-parse", "--verify", "HEAD"], dir)?;
    if head.len() < 40 || !head.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let status = run_git_output(
        &["-c", "core.fsmonitor=false", "status", "--porcelain"],
        dir,
    )?;
    Some(WorkspaceRevision {
        head,
        dirty: !status.is_empty(),
    })
}

fn run_git_timed(args: &[&str], dir: &Path) -> Option<String> {
    run_git_output(args, dir).filter(|s| !s.is_empty())
}

/// The trimmed output of a successful git command in `dir`, possibly empty.
fn run_git_output(args: &[&str], dir: &Path) -> Option<String> {
    use std::sync::mpsc;
    use std::thread;

    let dir = dir.to_path_buf();
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = std::process::Command::new("git")
            .args(&args)
            .current_dir(&dir)
            .output();
        let _ = tx.send(result);
    });

    let output = rx.recv_timeout(GIT_TIMEOUT).ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout[..output.stdout.len().min(GIT_OUTPUT_LIMIT)]);
    Some(raw.trim().to_string())
}

// ─── The repositories of a workspace ─────────────────────────────────────────

/// One git repository as it stands: what a record of a step's work with it
/// compares before and after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryState {
    /// The repository's root: its working tree's top directory.
    pub root: std::path::PathBuf,
    /// The commit `HEAD` names; `None` before the first commit.
    pub head: Option<String>,
    /// A digest of what `git status --porcelain` reports: two equal digests
    /// mean the working tree changed in no way git reports.
    pub status: u64,
}

/// The git repositories of the workspace `dir`: the repository holding
/// `dir`, and each repository in a directory directly inside it, in that
/// order. Cheap: two git commands for each, each bounded by [`GIT_TIMEOUT`];
/// the repository's file-system monitor hook is not run.
///
/// # Errors
///
/// git cannot be run there (it is not installed, it did not answer in
/// time): the caller records that it could not tell, and never guesses.
pub fn workspace_repositories(dir: &Path) -> Result<Vec<RepositoryState>, String> {
    let mut roots: Vec<std::path::PathBuf> = Vec::new();
    if let Some(top) = git(&["rev-parse", "--show-toplevel"], dir)? {
        roots.push(std::path::PathBuf::from(top));
    }
    if let Ok(children) = std::fs::read_dir(dir) {
        let mut nested: Vec<std::path::PathBuf> = children
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.join(".git").exists())
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        nested.sort();
        for path in nested {
            if !roots.contains(&path) {
                roots.push(path);
            }
        }
    }
    roots
        .into_iter()
        .map(|root| {
            let head = git(&["rev-parse", "--verify", "-q", "HEAD"], &root)?;
            let status = git(
                &["-c", "core.fsmonitor=false", "status", "--porcelain"],
                &root,
            )?
            .unwrap_or_default();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            std::hash::Hash::hash(&status, &mut hasher);
            Ok(RepositoryState {
                root,
                head,
                status: std::hash::Hasher::finish(&hasher),
            })
        })
        .collect()
}

/// The trimmed output of git `args` in `dir`: `Ok(None)` when git ran and
/// said no (not a repository, no such revision), `Err` when it could not be
/// run or did not answer within [`GIT_TIMEOUT`].
fn git(args: &[&str], dir: &Path) -> Result<Option<String>, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let owned: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let at = dir.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(
            std::process::Command::new("git")
                .args(&owned)
                .current_dir(&at)
                .stdin(std::process::Stdio::null())
                .output(),
        );
    });
    match rx.recv_timeout(GIT_TIMEOUT) {
        Err(_) => Err(format!(
            "git {} did not answer within {} s",
            args.first().copied().unwrap_or_default(),
            GIT_TIMEOUT.as_secs()
        )),
        Ok(Err(e)) => Err(format!("git cannot be run: {e}")),
        Ok(Ok(output)) => Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())),
    }
}

impl GitContext {
    /// Returns true if no git data was found.
    pub fn is_empty(&self) -> bool {
        self.branch.is_none() && self.commit.is_none()
    }

    /// Format as a system-prompt section.  Returns `None` for an empty context.
    pub fn to_prompt_section(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut lines = vec!["## Git Context".to_string()];
        if let Some(branch) = &self.branch {
            lines.push(format!("Branch: {branch}"));
        }
        if let Some(commit) = &self.commit {
            lines.push(format!("Commit: {commit}"));
        }
        if let Some(remote) = &self.remote_url {
            lines.push(format!("Remote: {remote}"));
        }
        if self.dirty_count > 0 {
            lines.push(format!("Uncommitted changes: {} file(s)", self.dirty_count));
        } else if self.commit.is_some() {
            lines.push("Working tree: clean".to_string());
        }
        Some(lines.join("\n"))
    }
}

// ─── Unit tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_context_empty_returns_none_section() {
        let ctx = GitContext::default();
        assert!(ctx.is_empty());
        assert!(ctx.to_prompt_section().is_none());
    }

    #[test]
    fn git_context_with_data_formats_section() {
        let ctx = GitContext {
            branch: Some("feat/headless".to_string()),
            commit: Some("d3adb33".to_string()),
            remote_url: Some("git@github.com:acme/sven.git".to_string()),
            dirty_count: 3,
        };
        let section = ctx.to_prompt_section().unwrap();
        assert!(section.contains("Git Context"));
        assert!(section.contains("feat/headless"));
        assert!(section.contains("d3adb33"));
        assert!(section.contains("3 file(s)"));
    }

    #[test]
    fn git_context_clean_working_tree_label() {
        let ctx = GitContext {
            branch: Some("main".to_string()),
            commit: Some("abc1234".to_string()),
            remote_url: None,
            dirty_count: 0,
        };
        let section = ctx.to_prompt_section().unwrap();
        assert!(section.contains("clean"));
    }

    #[test]
    fn a_workspace_names_the_repository_holding_it_and_those_directly_inside() {
        let run = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
                .args(args)
                .current_dir(dir)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(workspace_repositories(plain.path()), Ok(Vec::new()));

        let nested = plain.path().join("lib");
        std::fs::create_dir(&nested).unwrap();
        run(&nested, &["init", "-q"]);
        let found = workspace_repositories(plain.path()).unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].root, nested.canonicalize().unwrap());
        assert_eq!(found[0].head, None, "no commit yet");

        run(&nested, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let committed = workspace_repositories(plain.path()).unwrap();
        assert!(committed[0].head.is_some());
        std::fs::write(nested.join("new.txt"), "x").unwrap();
        let changed = workspace_repositories(plain.path()).unwrap();
        assert_eq!(changed[0].head, committed[0].head);
        assert_ne!(changed[0].status, committed[0].status, "the tree changed");
    }
}
