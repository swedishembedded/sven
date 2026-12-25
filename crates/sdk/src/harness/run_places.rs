// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Where a harness run works: the workspace its tools are confined to, its
//! private directory, and whether its trajectory file outlives it.

use super::HarnessRun;
use crate::error::CallError;

impl HarnessRun {
    /// Runs this harness in `dir` instead of the engine's project root: the
    /// run's file, search and shell tools, its gates and its snapshot reads are
    /// all rooted there, so one engine can serve many runs at once, each in its
    /// own tree (the host lays the tree out before the run and reads it after;
    /// the harness never creates it). Tools the host registered on the engine
    /// itself keep the root they were built with.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when `dir` is not an existing directory.
    pub fn in_workspace(mut self, dir: impl AsRef<std::path::Path>) -> Result<Self, CallError> {
        let scope = sven_tool_api::PathScope::confined(dir.as_ref()).map_err(|e| {
            CallError::Precondition(format!(
                "workspace {} is not usable: {e}",
                dir.as_ref().display()
            ))
        })?;
        self.workspace = Some(scope);
        Ok(self)
    }

    /// Gives the run the private directory `dir` (`{{ run.scratchpad }}`),
    /// created if it is missing. Without this a run uses the directory its
    /// checkpoint recorded, else the one its document names
    /// (`execution.scratchpad`), else a fresh one under the system temporary
    /// directory. It must be an absolute path that is neither inside the
    /// workspace nor holds it; [`Self::execute`] refuses it otherwise.
    #[must_use]
    pub fn with_scratchpad(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.scratchpad_choice = Some(dir.into());
        self
    }

    /// The run's private directory, once [`Self::execute`] has settled it.
    /// It holds the run's audit log (`audit.jsonl`) and whatever its gates
    /// leave, and is kept after the run.
    #[must_use]
    pub fn scratchpad(&self) -> Option<&std::path::Path> {
        self.run_values
            .scratchpad
            .as_deref()
            .map(std::path::Path::new)
    }

    /// Keeps the trajectory file (`{{ run.trajectory_file }}`), final after the run;
    /// by default it is removed when the run ends, however it ends.
    #[must_use]
    pub fn keep_trajectory_file(mut self) -> Self {
        self.keep_trajectory_file = true;
        self
    }
}
