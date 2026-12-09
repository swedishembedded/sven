// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>

//! The workspace's packages as `cargo metadata --no-deps` describes them.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

pub struct Package {
    pub name: String,
    pub manifest_dir: PathBuf,
    /// (dep name, is_normal_dependency)
    pub deps: Vec<(String, bool)>,
    /// The package's library and binary targets.
    pub targets: Vec<Target>,
}

pub struct Target {
    pub name: String,
    pub src_path: PathBuf,
    pub is_lib: bool,
    pub is_bin: bool,
}

pub fn cargo_metadata(workspace_root: &Path) -> Result<Vec<Package>> {
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(workspace_root)
        .output()
        .context("running `cargo metadata`")?;
    if !out.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).context("parsing cargo metadata JSON")?;
    let mut packages = Vec::new();
    for p in v["packages"].as_array().context("packages[] missing")? {
        let name = p["name"]
            .as_str()
            .context("package.name missing")?
            .to_string();
        let manifest_path = p["manifest_path"]
            .as_str()
            .context("package.manifest_path missing")?;
        let manifest_dir = PathBuf::from(manifest_path)
            .parent()
            .context("manifest_path has no parent")?
            .to_path_buf();
        let mut deps = Vec::new();
        for d in p["dependencies"]
            .as_array()
            .context("dependencies[] missing")?
        {
            let dep_name = d["name"]
                .as_str()
                .context("dependency.name missing")?
                .to_string();
            // kind is null for a normal dependency, "dev" or "build" otherwise.
            let is_normal = d["kind"].is_null();
            deps.push((dep_name, is_normal));
        }
        let mut targets = Vec::new();
        for t in p["targets"].as_array().context("targets[] missing")? {
            let kinds: Vec<&str> = t["kind"]
                .as_array()
                .context("target.kind missing")?
                .iter()
                .filter_map(|k| k.as_str())
                .collect();
            let is_lib = kinds.iter().any(|k| {
                matches!(
                    *k,
                    "lib" | "rlib" | "cdylib" | "dylib" | "staticlib" | "proc-macro"
                )
            });
            targets.push(Target {
                name: t["name"]
                    .as_str()
                    .context("target.name missing")?
                    .to_string(),
                src_path: PathBuf::from(t["src_path"].as_str().context("target.src_path missing")?),
                is_lib,
                is_bin: kinds.contains(&"bin"),
            });
        }
        packages.push(Package {
            name,
            manifest_dir,
            deps,
            targets,
        });
    }
    Ok(packages)
}
