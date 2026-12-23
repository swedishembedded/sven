// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for recording which repositories
// automated agent work read and changed, for its clients. If your team needs
// expertise in coordinating agents that share a workspace then you can
// procure our services by sending an email to info@swedishembedded.com.
//! The repositories a harness run's step executions used (RUN-8): the git
//! repositories of the run's workspace, with their commits when a step
//! started and when its attempt ended, and whether the attempt changed them.
//!
//! Read with git on the journal's blocking writer, so a step's record names
//! them before the step's work starts. A workspace git cannot read (git is
//! missing, it does not answer) is recorded once as a diagnostic flag and the
//! run goes on; nothing is guessed.

use std::collections::HashMap;
use std::path::PathBuf;

use sven_journal::{Access, AttemptOutcome, Body, DiagnosticKind, Folded, RepositoryUse};
use sven_workspace::{workspace_repositories, RepositoryState};

/// What a run knows of its workspace's repositories between a step's start
/// and its attempt's end.
#[derive(Default)]
pub(super) struct Repositories {
    /// The run's workspace; none, and nothing is recorded.
    root: Option<PathBuf>,
    /// The repositories as each running step execution (step, item) found
    /// them when it started.
    before: HashMap<(String, Option<String>), Vec<RepositoryState>>,
    /// Whether an unreadable workspace was recorded already.
    reported: bool,
}

impl Repositories {
    pub(super) fn in_workspace(root: Option<PathBuf>) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    /// Adds what is known of the repositories to the step and attempt
    /// entries of `folded`, and a flag when the workspace cannot be read.
    pub(super) fn complete(&mut self, folded: &mut Vec<Folded>) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let mut flag = None;
        for entry in folded.iter_mut() {
            let (step, item, ended) = match &entry.body {
                Body::StepStarted { step, item, .. } => (step.clone(), item.clone(), None),
                Body::AttemptEnded {
                    step,
                    item,
                    outcome,
                    ..
                } => (step.clone(), item.clone(), Some(*outcome)),
                _ => continue,
            };
            let now = match workspace_repositories(&root) {
                Ok(now) => now,
                Err(reason) => {
                    if !std::mem::replace(&mut self.reported, true) {
                        flag = Some(Folded {
                            thread: entry.thread.clone(),
                            body: Body::DiagnosticFlag {
                                flag: DiagnosticKind::Error,
                                detail: format!(
                                    "the repositories of {} could not be read: {reason}",
                                    root.display()
                                ),
                                refs: Vec::new(),
                            },
                        });
                    }
                    continue;
                }
            };
            let key = (step, item);
            let used = match ended {
                None => {
                    let used = now.iter().map(started).collect();
                    self.before.insert(key, now);
                    used
                }
                Some(outcome) => {
                    let before = if outcome == AttemptOutcome::Retried {
                        self.before.get(&key).cloned().unwrap_or_default()
                    } else {
                        self.before.remove(&key).unwrap_or_default()
                    };
                    now.iter()
                        .map(|after| {
                            ended_with(before.iter().find(|b| b.root == after.root), after)
                        })
                        .collect()
                }
            };
            match &mut entry.body {
                Body::StepStarted { repositories, .. }
                | Body::AttemptEnded { repositories, .. } => {
                    *repositories = used;
                }
                _ => {}
            }
        }
        folded.extend(flag);
    }
}

/// A repository as a step found it when it started: in its workspace, so
/// read; its commit then.
fn started(state: &RepositoryState) -> RepositoryUse {
    RepositoryUse {
        path: state.root.display().to_string(),
        access: Access::Read,
        commit_before: state.head.clone(),
        commit_after: None,
    }
}

/// What an attempt did with a repository it found as `before` (none: the
/// repository appeared during the attempt) and left as `after`: written when
/// its commit or anything `git status` reports changed, read otherwise.
fn ended_with(before: Option<&RepositoryState>, after: &RepositoryState) -> RepositoryUse {
    let wrote = before.is_none_or(|b| b.head != after.head || b.status != after.status);
    RepositoryUse {
        path: after.root.display().to_string(),
        access: if wrote { Access::Write } else { Access::Read },
        commit_before: before.and_then(|b| b.head.clone()),
        commit_after: after.head.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(head: &str, status: u64) -> RepositoryState {
        RepositoryState {
            root: PathBuf::from("/w/repo"),
            head: Some(head.into()),
            status,
        }
    }

    #[test]
    fn an_attempt_wrote_a_repository_when_its_commit_or_its_tree_changed() {
        let access = |before: Option<&RepositoryState>, after| ended_with(before, &after).access;
        assert_eq!(access(Some(&state("a", 1)), state("a", 1)), Access::Read);
        assert_eq!(access(Some(&state("a", 1)), state("b", 1)), Access::Write);
        assert_eq!(access(Some(&state("a", 1)), state("a", 2)), Access::Write);
        assert_eq!(access(None, state("a", 1)), Access::Write, "it appeared");
        let used = ended_with(Some(&state("a", 1)), &state("b", 1));
        assert_eq!(
            (used.commit_before.as_deref(), used.commit_after.as_deref()),
            (Some("a"), Some("b"))
        );
    }
}
