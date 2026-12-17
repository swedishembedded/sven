// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for letting an agent keep its audit
// trail and memory while it is confined to a project, for its clients. If your
// team needs expertise in least-privilege agent hosting then you can procure
// our services by sending an email to info@swedishembedded.com.
//! What a session keeps on its user's computer, named in one place so a host
//! that confines itself (`sven rc`) can grant exactly that: the project's
//! audit log and the semantic memory store.

use std::path::{Path, PathBuf};

use anyhow::Context as _;

/// The paths a session writes outside its project.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SessionState {
    /// Directories that are the session's own and hold nothing else: the
    /// memory store's (its database creates journal files beside itself).
    pub dirs: Vec<PathBuf>,
    /// Single files: the project's audit log, and the lock file every append
    /// to it takes beside it. Never the audit directory, which holds the
    /// other projects' logs.
    pub files: Vec<PathBuf>,
}

/// Makes what a session of `project_root` keeps (with its memory store below
/// `home`) exist, and names it. Done by a host before it confines itself,
/// because the confinement grants only paths that exist.
///
/// # Errors
///
/// A directory or file cannot be created.
pub fn prepare_session_state(
    project_root: &Path,
    home: Option<&Path>,
) -> anyhow::Result<SessionState> {
    let mut state = SessionState::default();
    let audit = crate::default_audit_log(Some(project_root));
    if let Some(dir) = audit.parent() {
        std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
    }
    for file in [sven_executors::lock_path_for(&audit), audit] {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)
            .with_context(|| file.display().to_string())?;
        state.files.push(file);
    }
    #[cfg(feature = "memory")]
    if let Ok(database) = sven_memory_sqlite::SqliteMemory::default_path(home) {
        if let Some(dir) = database.parent() {
            std::fs::create_dir_all(dir).with_context(|| dir.display().to_string())?;
            state.dirs.push(dir.to_path_buf());
        }
    }
    #[cfg(not(feature = "memory"))]
    let _ = home;
    Ok(state)
}
