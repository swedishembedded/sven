// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in packaging agent workflows with
// the skills and scripts they run then you can procure our services by
// sending an email to info@swedishembedded.com.
//! The skills and scripts a loop revision carries beside its workflows
//! (`sven_harness_spec::resources`): written out when a run's harness is
//! loaded, so one digest names everything the run executes.
//!
//! The files go to the conversation's package directory
//! (`<conversation>/.sven/package`), replaced as a whole each time. The
//! package's `skills/` are copied to where the run's agents find skills in
//! the workspace, its `bin/` goes first on the `PATH` of the commands the
//! run's tools start, and a loop that declares the input `package_dir` is
//! given the package directory, for the gates that read its data.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sven_sdk::harness_plan::{HarnessBundle, HarnessPlan};

/// The input a loop declares to be given the package directory.
const PACKAGE_DIR_INPUT: &str = "package_dir";

/// A package written out for a run.
pub(super) struct Package {
    pub(super) dir: PathBuf,
}

impl Package {
    /// The package `bundle` is laid out as in `workspace`, written or not;
    /// `None` when the bundle carries no resources.
    pub(super) fn of(bundle: &HarnessBundle, workspace: &Path) -> Option<Self> {
        (!bundle.resources.is_empty()).then(|| Self {
            dir: workspace.join(".sven").join("package"),
        })
    }

    /// Writes the resources of `bundle` out, its skills where the agents in
    /// `workspace` find skills. `None` when the bundle carries none.
    ///
    /// # Errors
    ///
    /// A resource the package rules refuse, or a file that cannot be written.
    pub(super) fn lay_out(bundle: &HarnessBundle, workspace: &Path) -> Result<Option<Self>> {
        let Some(package) = Self::of(bundle, workspace) else {
            return Ok(None);
        };
        let dir = &package.dir;
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| dir.display().to_string()),
        }
        sven_harness_spec::resources::materialize(&bundle.resources, dir)?;
        let skills = dir.join("skills");
        if skills.is_dir() {
            copy_tree(&skills, &workspace.join(".agents").join("skills"))?;
        }
        Ok(Some(package))
    }

    /// The package's scripts, when it has any.
    pub(super) fn bin(&self) -> Option<PathBuf> {
        let bin = self.dir.join("bin");
        bin.is_dir().then_some(bin)
    }

    /// `inputs` with the package directory added when the loop declares the
    /// input for it. An input the sender gave under that name is replaced:
    /// the sender cannot know where the package is.
    pub(super) fn bind_inputs(&self, plan: &HarnessPlan, inputs: Value) -> Value {
        let declared = plan
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.contains_key(PACKAGE_DIR_INPUT));
        if !declared {
            return inputs;
        }
        let mut inputs = match inputs {
            Value::Null => json!({}),
            other => other,
        };
        if let Some(map) = inputs.as_object_mut() {
            map.insert(
                PACKAGE_DIR_INPUT.to_string(),
                json!(self.dir.display().to_string()),
            );
        }
        inputs
    }
}

/// Copies what is in directory `from` into `to` (created): files and
/// directories only, the copies writable.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        } else {
            bail!("{} is not a file or directory", entry.path().display());
        }
    }
    Ok(())
}
