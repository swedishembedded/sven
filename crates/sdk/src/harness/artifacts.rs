// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Artifact values of a harness run: resolving the artifact inputs to local
//! files before the run starts, and returning the files its artifact outputs
//! name as artifacts.
//!
//! An artifact is `{id, digest}` (`sven_harness_spec::ArtifactRef`). Where its
//! bytes are is the [`ArtifactResolver`]'s business: a directory on this
//! machine ([`ArtifactDirectory`]) or a server that stores versions. Every
//! resolved file is read and checked against the digest before the run uses
//! it, so a resolver can be wrong but never silently.
//!
//! Swedish Embedded AB implements solutions for passing versioned files
//! between automated runs for its clients. If your team needs expertise in
//! traceable agent inputs and outputs then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sven_harness_spec::{ArtifactRef, HarnessPlan, IOType};

use super::run::{HarnessFailure, HarnessRun};
use crate::error::CallError;

/// Finds the local file that holds an artifact version's bytes.
#[async_trait]
pub trait ArtifactResolver: Send + Sync {
    /// The file holding `artifact`'s bytes. The run checks them against the
    /// digest; the resolver need not.
    ///
    /// # Errors
    ///
    /// Why the version cannot be had, for the person who started the run.
    async fn resolve(&self, artifact: &ArtifactRef) -> Result<PathBuf, String>;
}

/// Artifact versions kept as files in one directory, each named by its id.
#[derive(Debug, Clone)]
pub struct ArtifactDirectory {
    dir: PathBuf,
}

impl ArtifactDirectory {
    /// Versions are the files directly in `dir`.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
}

#[async_trait]
impl ArtifactResolver for ArtifactDirectory {
    async fn resolve(&self, artifact: &ArtifactRef) -> Result<PathBuf, String> {
        let plain = !artifact.id.contains(['/', '\\', '\0']) && artifact.id != "..";
        if !plain {
            return Err(format!("`{}` cannot name a file", artifact.id));
        }
        let file = self.dir.join(&artifact.id);
        if file.is_file() {
            Ok(file)
        } else {
            Err(format!(
                "{} holds no version `{}`",
                self.dir.display(),
                artifact.id
            ))
        }
    }
}

impl HarnessRun {
    /// Resolves the run's artifact inputs through `resolver`. Without one,
    /// an artifact input must name its file in the workspace (`path`).
    #[must_use]
    pub fn with_artifact_resolver(mut self, resolver: Arc<dyn ArtifactResolver>) -> Self {
        self.artifacts = Some(resolver);
        self
    }
}

/// The file `path` names inside the workspace `root`, links resolved; `None`
/// when it is not a file there.
pub(super) fn inside(root: &Path, path: &str) -> Option<PathBuf> {
    if !sven_harness_spec::is_workspace_path(path) {
        return None;
    }
    let real = root.join(path).canonicalize().ok()?;
    let root = root.canonicalize().ok()?;
    (real.starts_with(root) && real.is_file()).then_some(real)
}

/// `sha256:<hex>` of the file at `path`.
fn file_digest(path: &Path) -> std::io::Result<String> {
    Ok(format!("sha256:{:x}", Sha256::digest(std::fs::read(path)?)))
}

/// Gives every artifact input of `inputs` the `path` of its bytes, checked
/// against its digest: the resolver's file, else the workspace file the input
/// names. Inputs of other types and absent ones are left alone.
pub(super) async fn resolve_inputs(
    plan: &HarnessPlan,
    inputs: &mut Value,
    root: Option<&Path>,
    resolver: Option<&dyn ArtifactResolver>,
) -> Result<(), CallError> {
    let mut problems = Vec::new();
    for (name, input) in plan.inputs.iter().flatten() {
        if input.ty != IOType::Artifact {
            continue;
        }
        let Some(value) = inputs.get_mut(name).filter(|v| !v.is_null()) else {
            continue;
        };
        let Some(mut artifact) = ArtifactRef::from_value(value) else {
            problems.push(format!("`{name}` is not an artifact {{id, digest}}"));
            continue;
        };
        let file = match (resolver, &artifact.path, root) {
            (Some(resolver), _, _) => resolver.resolve(&artifact).await,
            (None, Some(path), Some(root)) => {
                inside(root, path).ok_or_else(|| format!("{path} is not a file in the workspace"))
            }
            (None, Some(path), None) => {
                Err(format!("{path} names a file, but the run has no workspace"))
            }
            (None, None, _) => Err("the run has no artifact resolver and it names no path".into()),
        };
        match file.and_then(|file| {
            let digest = file_digest(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            Ok((file, digest))
        }) {
            Ok((file, digest)) if digest == artifact.digest => {
                if resolver.is_some() {
                    artifact.path = Some(file.display().to_string());
                }
                *value = artifact.to_value();
            }
            Ok((_, digest)) => problems.push(format!(
                "`{name}` ({}): its bytes have digest {digest}, not {}",
                artifact.id, artifact.digest
            )),
            Err(why) => problems.push(format!("`{name}` ({}): {why}", artifact.id)),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(CallError::Precondition(problems.join("; ")))
    }
}

/// The run's result with every artifact output that is a workspace path
/// replaced by the artifact of that file: its id is its digest until a store
/// gives it another. A file that is not there fails the run with
/// `invalid_output`.
pub(super) fn publish_outputs(
    plan: &HarnessPlan,
    result: Result<Value, HarnessFailure>,
    root: Option<&Path>,
) -> Result<Value, HarnessFailure> {
    let Ok(Value::Object(mut returned)) = result else {
        return result;
    };
    let mut problems = Vec::new();
    for (name, output) in plan.outputs.iter().flatten() {
        if output.ty != IOType::Artifact {
            continue;
        }
        let Some(Value::String(path)) = returned.get(name).cloned() else {
            continue;
        };
        let digest = match root.and_then(|root| inside(root, &path)) {
            Some(file) => file_digest(&file).map_err(|e| e.to_string()),
            None => Err("it is not a file in the workspace".to_string()),
        };
        match digest {
            Ok(digest) => {
                let artifact = ArtifactRef {
                    id: digest.clone(),
                    digest,
                    path: Some(path),
                };
                returned.insert(name.clone(), artifact.to_value());
            }
            Err(why) => problems.push(format!("output `{name}` names {path}: {why}")),
        }
    }
    if problems.is_empty() {
        Ok(Value::Object(returned))
    } else {
        Err(HarnessFailure {
            code: "invalid_output".into(),
            message: problems.join("; "),
        })
    }
}
