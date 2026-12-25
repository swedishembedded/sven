// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven harness run --outputs DIR`: a copy of every file the run publishes,
//! at `DIR/<path>` under the path it was published as, made when the task
//! publishes it.
//!
//! Only regular files inside the workspace are copied, and only to places
//! inside `DIR`: a published path that is absolute or climbs out with `..`,
//! a source that is a symbolic link or resolves outside the workspace, and
//! a destination that resolves outside `DIR` (a link planted there) are
//! refused with a message, and the run goes on.
//!
//! Swedish Embedded AB implements solutions for collecting what automated
//! agent runs deliver for its clients. If your team needs expertise in agent
//! workflow integration then you can procure our services by sending an
//! email to info@swedishembedded.com.

use std::path::{Component, Path, PathBuf};

/// Where a run's published files are copied from and to.
#[derive(Clone, Debug)]
pub(super) struct Outputs {
    workspace: PathBuf,
    dir: PathBuf,
}

impl Outputs {
    /// Copies from `workspace` into `dir`, created when missing.
    pub(super) fn new(workspace: &Path, dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .and_then(|()| dir.canonicalize())
            .and_then(|dir| Ok((workspace.canonicalize()?, dir)))
            .map(|(workspace, dir)| Self { workspace, dir })
            .map_err(|e| format!("--outputs {}: {e}", dir.display()))
    }

    /// Copies each published `path`, reporting each one refused on stderr.
    pub(super) fn copy<'a>(&self, paths: impl IntoIterator<Item = &'a str>) {
        for path in paths {
            if let Err(reason) = self.copy_one(path) {
                eprintln!("[sven:harness] output {path} not copied: {reason}");
            }
        }
    }

    fn copy_one(&self, path: &str) -> Result<(), String> {
        let relative = Path::new(path);
        if !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err("the path leaves the directory".into());
        }
        let source = self.workspace.join(relative);
        let meta = std::fs::symlink_metadata(&source).map_err(|e| e.to_string())?;
        if !meta.is_file() {
            return Err("not a regular file".into());
        }
        let resolved = source.canonicalize().map_err(|e| e.to_string())?;
        if !resolved.starts_with(&self.workspace) {
            return Err("the file is outside the workspace".into());
        }
        let target = self.dir.join(relative);
        let parent = target.parent().unwrap_or(&self.dir);
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let inside = parent
            .canonicalize()
            .map_err(|e| e.to_string())?
            .starts_with(&self.dir);
        if !inside {
            return Err("the destination is outside the outputs directory".into());
        }
        if std::fs::symlink_metadata(&target).is_ok_and(|m| !m.is_file()) {
            return Err("the destination is not a regular file".into());
        }
        std::fs::copy(&resolved, &target)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A published path that escapes either directory is refused; a plain
    /// nested one is copied.
    #[test]
    fn only_files_inside_both_directories_are_copied() {
        let workspace = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(workspace.path().join("a")).unwrap();
        std::fs::write(workspace.path().join("a/ok.txt"), "ok").unwrap();
        std::fs::write(outside.path().join("secret"), "s").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path().join("secret"), workspace.path().join("link"))
            .unwrap();
        let outputs = Outputs::new(workspace.path(), dir.path()).unwrap();

        assert!(outputs.copy_one("a/ok.txt").is_ok());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a/ok.txt")).unwrap(),
            "ok"
        );
        assert!(outputs.copy_one("../secret").is_err());
        let elsewhere = tempfile::NamedTempFile::new().unwrap();
        assert!(outputs
            .copy_one(&elsewhere.path().display().to_string())
            .is_err());
        #[cfg(unix)]
        {
            assert!(outputs.copy_one("link").is_err());
            // A link planted in the outputs directory is not written through.
            std::fs::write(workspace.path().join("b.txt"), "b").unwrap();
            std::os::unix::fs::symlink(outside.path(), dir.path().join("sub")).unwrap();
            std::fs::create_dir(workspace.path().join("sub")).unwrap();
            std::fs::write(workspace.path().join("sub/x"), "x").unwrap();
            assert!(outputs.copy_one("sub/x").is_err());
            assert!(!outside.path().join("x").exists());
        }
    }
}
