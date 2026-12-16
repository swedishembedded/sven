// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! A bench task's fixture, as a workspace a turn works in: the task's
//! starting repository (its `workspace.toml`: the committed fixture tree as
//! one root commit), on the branch the task's instruction names for the
//! agent's work, and the task's prompt and mock-provider script. A capacity
//! fixture is a task with a `web.toml` when its turns fetch pages from a
//! stub web server ([`Web`]).

use std::path::{Path, PathBuf};

use serde::Deserialize;
use tokio::process::Command;

/// The branch the task's instruction delivers its commits on.
const AGENT_BRANCH: &str = "agent-work";

#[derive(Deserialize)]
struct WorkspaceToml {
    /// The fixture tree, relative to the bench root the task lives under.
    tree: String,
    branch: String,
    /// `Name <email>`.
    author: String,
    /// `<unix seconds> <utc offset>`.
    date: String,
    message: String,
}

/// The stub web a fixture's turns fetch from (`web.toml`): the one host its
/// pages answer for, and the directory they are served from.
#[derive(Debug, Clone, Deserialize)]
pub struct Web {
    /// The host name the pages are served for (`research.capacity.invalid`).
    pub host: String,
    /// The pages' directory, relative to the fixture's own.
    pub root: PathBuf,
}

/// A bench task a turn runs.
#[derive(Debug, Clone)]
pub struct Task {
    /// What the agent is asked (`instruction.md`).
    pub prompt: String,
    /// The mock provider's script (`mock-responses.yaml`).
    pub mock_responses: PathBuf,
    /// The stub web the turns fetch from, with the pages' directory made absolute.
    pub web: Option<Web>,
    fixture: PathBuf,
    branch: String,
    author: (String, String),
    date: String,
    message: String,
}

impl Task {
    /// Reads the task in `dir`.
    ///
    /// # Errors
    ///
    /// A file the task needs is missing or malformed, or its fixture tree is
    /// under none of the directories above `dir`.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let dir = dir
            .canonicalize()
            .map_err(|e| format!("the task {}: {e}", dir.display()))?;
        let read = |name: &str| {
            std::fs::read_to_string(dir.join(name))
                .map_err(|e| format!("the task {}: {name}: {e}", dir.display()))
        };
        let workspace: WorkspaceToml = toml::from_str(&read("workspace.toml")?)
            .map_err(|e| format!("the task's workspace.toml: {e}"))?;
        let mock_responses = dir.join("mock-responses.yaml");
        if !mock_responses.is_file() {
            return Err(format!(
                "the task {} has no mock-responses.yaml",
                dir.display()
            ));
        }
        let web = match std::fs::read_to_string(dir.join("web.toml")) {
            Ok(text) => {
                let web: Web =
                    toml::from_str(&text).map_err(|e| format!("the task's web.toml: {e}"))?;
                let root = dir.join(&web.root);
                if !root.is_dir() {
                    return Err(format!(
                        "the task's web root {} is not a directory",
                        root.display()
                    ));
                }
                Some(Web { root, ..web })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("the task's web.toml: {e}")),
        };
        let fixture = dir
            .ancestors()
            .map(|above| above.join(&workspace.tree))
            .find(|tree| tree.is_dir())
            .ok_or_else(|| {
                format!(
                    "the fixture {} is under no directory above {}",
                    workspace.tree,
                    dir.display()
                )
            })?;
        let (name, email) = workspace
            .author
            .split_once(" <")
            .map(|(name, email)| (name.to_string(), email.trim_end_matches('>').to_string()))
            .ok_or_else(|| {
                format!(
                    "the task's author {:?} is not `Name <email>`",
                    workspace.author
                )
            })?;
        Ok(Self {
            prompt: read("instruction.md")?,
            mock_responses,
            web,
            fixture,
            branch: workspace.branch,
            author: (name, email),
            date: workspace.date,
            message: workspace.message,
        })
    }

    /// Makes `dest` (which must not exist) the task's starting repository,
    /// checked out on the agent's branch.
    ///
    /// # Errors
    ///
    /// The fixture cannot be copied or committed.
    pub async fn prepare(&self, dest: &Path) -> Result<(), String> {
        let (from, to) = (self.fixture.clone(), dest.to_path_buf());
        tokio::task::spawn_blocking(move || copy_tree(&from, &to))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("copying the fixture to {}: {e}", dest.display()))?;
        let (name, email) = &self.author;
        let commit = [
            ("GIT_AUTHOR_NAME", name.as_str()),
            ("GIT_AUTHOR_EMAIL", email),
            ("GIT_COMMITTER_NAME", name),
            ("GIT_COMMITTER_EMAIL", email),
            ("GIT_AUTHOR_DATE", &self.date),
            ("GIT_COMMITTER_DATE", &self.date),
        ];
        git(dest, &["init", "-q", "-b", &self.branch], &commit).await?;
        git(dest, &["add", "-A"], &commit).await?;
        git(dest, &["commit", "-q", "-m", &self.message], &commit).await?;
        git(dest, &["checkout", "-q", "-b", AGENT_BRANCH], &commit).await?;
        // The agent's own commits are made as the task's author too.
        git(dest, &["config", "user.name", name], &commit).await?;
        git(dest, &["config", "user.email", email], &commit).await
    }
}

async fn git(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<(), String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .envs(env.iter().copied())
        .output()
        .await
        .map_err(|e| format!("git: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}
