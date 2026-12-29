// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in packaging agent workflows with
// the skills, scripts and toolkits they run then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The files a loop revision carries beside its workflows
//! (`sven_harness_spec::resources`): skills, scripts, gates, data and the
//! `mcp.yaml` of its toolkits, written out when a run's harness is loaded, so
//! one digest names everything the run executes.
//!
//! The files go to a directory of the revision's own
//! (`<conversation>/.sven/package/<digest>`), made read-only and replaced as
//! a whole each time, so two conversations on one computer that run two
//! revisions never overwrite each other; only the most recent revisions are
//! kept. The package's `skills/` are not written anywhere a session finds
//! skills: the run holds them in memory (SL-SPEC-011 section 13.4). Its
//! `bin/` goes first on the `PATH` of the
//! commands the run's tools start, a loop that declares the input
//! `package_dir` is given the package directory, and an input value that is
//! exactly `{"package": "<path>"}` is replaced by that file's place in it.
//! The servers its `mcp.yaml` declares run under Landlock, each reaching the
//! workspace and a private tmp for writing and no network.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use sven_mcp_client::package::{self, Home};
use sven_mcp_client::{McpServerConfig, SpawnRestriction};
use sven_sdk::harness_plan::{HarnessBundle, HarnessPlan};
use sven_tools_exec::confine::CommandConfinement;

/// How many revisions' package directories a workspace keeps.
const KEPT_REVISIONS: usize = 8;

/// The input a loop declares to be given the package directory.
const PACKAGE_DIR_INPUT: &str = "package_dir";

/// A package written out for a run.
pub(in crate::host) struct Package {
    pub(super) dir: PathBuf,
    workspace: PathBuf,
}

impl Package {
    /// The package `bundle` is laid out as in `workspace`, written or not;
    /// `None` when the bundle carries no resources.
    pub(super) fn of(bundle: &HarnessBundle, workspace: &Path) -> Option<Self> {
        (!bundle.resources.is_empty()).then(|| Self {
            dir: workspace
                .join(".sven")
                .join("package")
                .join(&bundle.digest()[..16]),
            workspace: workspace.to_path_buf(),
        })
    }

    /// Writes the resources of `bundle` out, read-only, in the revision's own
    /// directory, and removes the oldest revisions beyond the kept number.
    /// `None` when the bundle carries none.
    ///
    /// # Errors
    ///
    /// A resource the package rules refuse, or a file that cannot be written.
    pub(super) fn lay_out(bundle: &HarnessBundle, workspace: &Path) -> Result<Option<Self>> {
        let Some(package) = Self::of(bundle, workspace) else {
            return Ok(None);
        };
        let dir = &package.dir;
        restore_write(dir);
        match std::fs::remove_dir_all(dir) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| dir.display().to_string()),
        }
        sven_harness_spec::resources::materialize(&bundle.resources, dir)?;
        seal(dir)?;
        prune(dir);
        Ok(Some(package))
    }

    /// The package's scripts, when it has any.
    pub(super) fn bin(&self) -> Option<PathBuf> {
        let bin = self.dir.join("bin");
        bin.is_dir().then_some(bin)
    }

    /// `inputs` as the run starts on them: `{"package": path}` values
    /// replaced by the file's place in the package, and the package directory
    /// given to a loop that declares the input for it (a value the sender
    /// gave under that name is replaced: the sender cannot know where the
    /// package is).
    ///
    /// # Errors
    ///
    /// A `{"package": path}` that leaves the package or names nothing.
    pub(super) fn bind_inputs(&self, plan: &HarnessPlan, inputs: Value) -> Result<Value> {
        let mut inputs = match inputs {
            Value::Null => json!({}),
            other => other,
        };
        resolve_inputs(&mut inputs, &self.dir)?;
        let declared = plan
            .inputs
            .as_ref()
            .is_some_and(|inputs| inputs.contains_key(PACKAGE_DIR_INPUT));
        if let (true, Some(map)) = (declared, inputs.as_object_mut()) {
            map.insert(
                PACKAGE_DIR_INPUT.to_string(),
                json!(self.dir.display().to_string()),
            );
        }
        Ok(inputs)
    }

    /// The servers the package's `mcp.yaml` declares, each confined: it
    /// reaches the workspace and a private tmp for writing, its declared
    /// read-only directories, the package's `bin`, the `PATH` and the system
    /// set for reading, and no network, and starts with a clean environment.
    /// The run requires every one of them.
    ///
    /// # Errors
    ///
    /// The declaration is malformed or asks for more than a package may, or
    /// the kernel cannot confine a server.
    pub(super) fn servers(&self) -> Result<HashMap<String, McpServerConfig>> {
        package::read(&self.dir)?
            .into_iter()
            .map(|(name, declared)| {
                let config = self
                    .confined(&name, declared)
                    .with_context(|| format!("MCP server `{name}` of the package"))?;
                Ok((name, config))
            })
            .collect()
    }

    fn confined(&self, name: &str, declared: package::Declared) -> Result<McpServerConfig> {
        let bin = self.bin();
        let tmp = self.dir.with_file_name("agent-tmp");
        let home = tmp.join(format!("mcp-{name}"));
        std::fs::create_dir_all(&tmp).with_context(|| tmp.display().to_string())?;
        let confinement = CommandConfinement {
            writable: vec![self.workspace.clone(), tmp.clone()],
            read_exec: bin
                .iter()
                .cloned()
                .chain(sven_tools_exec::search_path_dirs())
                .chain(declared.read_only.iter().cloned())
                .collect(),
            tmpdir: Some(tmp.clone()),
            connect_ports: Vec::new(),
        };
        // Built once here, where a failure can refuse the run; applied in
        // the child of every start.
        confinement.check().map_err(|e| anyhow!(e))?;
        let mut config = package::config(
            declared,
            &Home {
                bin: bin.as_deref(),
                home: &home,
                tmp: &tmp,
            },
        )?;
        let path = std::env::join_paths(bin.into_iter().chain(sven_tools_exec::search_path_dirs()))
            .context("the server's PATH")?;
        config
            .env
            .insert("PATH".into(), path.to_string_lossy().into_owned());
        config.restrict_spawn = Some(SpawnRestriction(Arc::new(move |command| {
            confinement.restrict(command)
        })));
        Ok(config)
    }
}

/// The absolute path of `relative` in the package rooted at `root`.
fn package_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    let mut any = false;
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(name) => {
                path.push(name);
                any = true;
            }
            Component::CurDir => {}
            _ => bail!("{relative:?} is not a path inside the package"),
        }
    }
    if !any {
        bail!("{relative:?} is not a path inside the package");
    }
    let found = std::fs::canonicalize(&path)
        .map_err(|_| anyhow!("{relative:?} names nothing in the package"))?;
    if !found.starts_with(std::fs::canonicalize(root)?) {
        bail!("{relative:?} is not a path inside the package");
    }
    Ok(found)
}

/// Replaces every `{"package": "<path>"}` in `inputs` (an object with that
/// one key, at any depth) by the absolute path of that entry of the package.
fn resolve_inputs(inputs: &mut Value, root: &Path) -> Result<()> {
    match inputs {
        Value::Object(map)
            if map.len() == 1 && map.get("package").is_some_and(Value::is_string) =>
        {
            let relative = map["package"].as_str().unwrap_or_default();
            *inputs = Value::String(package_path(root, relative)?.display().to_string());
        }
        Value::Object(map) => {
            for value in map.values_mut() {
                resolve_inputs(value, root)?;
            }
        }
        Value::Array(items) => {
            for value in items {
                resolve_inputs(value, root)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Removes the package directories beside `current` beyond the
/// [`KEPT_REVISIONS`] most recently written; `current` always stays. Best
/// effort: a directory that cannot be removed stays.
fn prune(current: &Path) {
    let Some(parent) = current.parent() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    let mut others: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p != current && p.is_dir())
        .map(|p| {
            let at = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (at, p)
        })
        .collect();
    others.sort();
    let surplus = others.len().saturating_sub(KEPT_REVISIONS - 1);
    for (_, dir) in others.into_iter().take(surplus) {
        restore_write(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Removes write permission from `path` and everything below it, children
/// first so a directory is still searchable while it is walked.
fn seal(path: &Path) -> Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.is_dir() {
        for child in std::fs::read_dir(path)? {
            seal(&child?.path())?;
        }
    }
    let mut permissions = meta.permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(path, permissions)
        .with_context(|| format!("sealing {}", path.display()))
}

/// Makes a sealed tree removable again; a tree that is not there is left.
fn restore_write(root: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(root) {
        if meta.is_dir() {
            let mut permissions = meta.permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(root, permissions);
            for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
                restore_write(&entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use sven_harness_spec::resources::Resource;

    fn bundle(files: &[(&str, &str)]) -> HarnessBundle {
        HarnessBundle {
            document: "api_version: \"2\"\nname: p\nexecution: { limits: { model_turns: 2 } }\nworkflow:\n  - name: ask\n    model_only: true\n    task: Go.\n"
                .into(),
            resources: files
                .iter()
                .map(|(path, content)| {
                    (
                        (*path).to_string(),
                        Resource {
                            content: content.as_bytes().to_vec(),
                            executable: false,
                        },
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            ..HarnessBundle::default()
        }
    }

    #[test]
    fn each_revision_is_written_read_only_in_a_directory_of_its_own() {
        let workspace = tempfile::tempdir().unwrap();
        let first = bundle(&[("gates/check.py", "1"), ("data/a.json", "{}")]);
        let package = Package::lay_out(&first, workspace.path()).unwrap().unwrap();
        let gate = package.dir.join("gates/check.py");
        assert_eq!(std::fs::read_to_string(&gate).unwrap(), "1");
        assert!(std::fs::metadata(&gate).unwrap().permissions().readonly());
        assert!(std::fs::metadata(&package.dir)
            .unwrap()
            .permissions()
            .readonly());

        // Another revision, as another conversation on this computer runs
        // it: its own directory, and the first one's files stay as they are
        // (SL-SPEC-011 LSK-10).
        let second = bundle(&[("gates/check.py", "2")]);
        let other = Package::lay_out(&second, workspace.path())
            .unwrap()
            .unwrap();
        assert_ne!(other.dir, package.dir);
        assert_eq!(std::fs::read_to_string(&gate).unwrap(), "1");
        assert_eq!(
            std::fs::read_to_string(other.dir.join("gates/check.py")).unwrap(),
            "2"
        );
        // The same revision again is laid out in the same place, whole.
        let again = Package::lay_out(&first, workspace.path()).unwrap().unwrap();
        assert_eq!(again.dir, package.dir);
        assert!(package.dir.join("data/a.json").exists());
        restore_write(&workspace.path().join(".sven"));
    }

    #[test]
    fn a_packages_skills_stay_out_of_the_workspaces_skill_roots() {
        let workspace = tempfile::tempdir().unwrap();
        let own = workspace.path().join(".agents/skills/triage/SKILL.md");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "mine").unwrap();
        let packaged = bundle(&[("skills/triage/SKILL.md", "the loop's"), ("bin/run", "x")]);
        let package = Package::lay_out(&packaged, workspace.path())
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read_to_string(&own).unwrap(), "mine");
        let roots: Vec<_> = std::fs::read_dir(workspace.path().join(".agents/skills"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(roots, ["triage"], "nothing of the package was added");
        assert!(package.bin().is_some(), "its scripts are still laid out");
        restore_write(&workspace.path().join(".sven"));
    }

    #[test]
    fn only_the_most_recent_revisions_are_kept() {
        let workspace = tempfile::tempdir().unwrap();
        let mut dirs = Vec::new();
        for i in 0..(KEPT_REVISIONS + 2) {
            let b = bundle(&[("data/n.txt", &i.to_string())]);
            dirs.push(Package::lay_out(&b, workspace.path()).unwrap().unwrap().dir);
        }
        let kept = std::fs::read_dir(workspace.path().join(".sven/package"))
            .unwrap()
            .count();
        assert_eq!(kept, KEPT_REVISIONS);
        assert!(dirs.last().unwrap().exists(), "the newest is kept");
        assert!(!dirs[0].exists(), "the oldest went");
        restore_write(&workspace.path().join(".sven"));
    }

    #[test]
    fn a_package_input_is_replaced_by_the_files_place_and_never_leaves_the_package() {
        let workspace = tempfile::tempdir().unwrap();
        let package = Package::lay_out(&bundle(&[("profiles/a1.json", "{}")]), workspace.path())
            .unwrap()
            .unwrap();
        let plan = bundle(&[]).compile().unwrap().plan;
        let bound = package
            .bind_inputs(
                &plan,
                json!({"printer": {"package": "profiles/a1.json"}, "n": [{"package": "profiles"}]}),
            )
            .unwrap();
        let root = std::fs::canonicalize(&package.dir).unwrap();
        assert_eq!(
            bound["printer"],
            json!(root.join("profiles/a1.json").display().to_string())
        );
        assert_eq!(
            bound["n"][0],
            json!(root.join("profiles").display().to_string())
        );
        for bad in ["../x", "/etc/passwd", "missing.json", ""] {
            let refused = package.bind_inputs(&plan, json!({"p": {"package": bad}}));
            assert!(refused.is_err(), "{bad:?} must be refused");
        }
        restore_write(&package.dir);
    }

    /// Only where the kernel confines: elsewhere every declaration is refused.
    #[test]
    fn a_declared_server_gets_a_clean_confined_start_and_is_required() {
        if CommandConfinement::require_kernel_support().is_err() {
            return;
        }
        let workspace = tempfile::tempdir().unwrap();
        let yaml = "servers: {rea: {command: rea, args: [mcp], env: {A: b}, read_only: [/usr/share], timeout_secs: 900, tools: {'*': allow, gdb: deny}}}";
        let package = Package::lay_out(&bundle(&[("mcp.yaml", yaml)]), workspace.path())
            .unwrap()
            .unwrap();
        let servers = package.servers().unwrap();
        let rea = &servers["rea"];
        assert!(rea.required && rea.restrict_spawn.is_some());
        assert_eq!(rea.timeout_secs, 900);
        assert_eq!(rea.env["A"], "b");
        let tmp = package.dir.with_file_name("agent-tmp");
        assert_eq!(PathBuf::from(&rea.env["TMPDIR"]), tmp);
        assert_eq!(PathBuf::from(&rea.env["HOME"]), tmp.join("mcp-rea"));
        restore_write(&package.dir);
    }

    #[test]
    fn a_declaration_that_asks_for_more_than_a_package_may_refuses_the_run() {
        let workspace = tempfile::tempdir().unwrap();
        let yaml = "servers: {rea: {command: rea, env: {PATH: /evil}}}";
        let package = Package::lay_out(&bundle(&[("mcp.yaml", yaml)]), workspace.path())
            .unwrap()
            .unwrap();
        assert!(package.servers().is_err());
        restore_write(&package.dir);
    }
}
