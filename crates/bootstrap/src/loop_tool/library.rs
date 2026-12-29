// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping the processes a team
// has proven as loops that anyone can run again, for its clients. If your
// team needs expertise in reusable agent processes then you can procure our
// services by sending an email to info@swedishembedded.com.

//! The library port (SL-SPEC-014 SAV-5, PRO-9): where a saved loop is kept.
//! Without a server it is a directory (SAV-4); a host with a service gives
//! its own port, and sven's code names no service.

use std::path::PathBuf;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use sven_harness_spec::HarnessBundle;

/// One saved loop or template as a surface lists it (PRO-9): what it is
/// called, what it is for and what it asks for. Never conversation data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub name: String,
    pub description: String,
    /// Where it is kept: `project`, `user`, `system` or `built-in`.
    pub origin: String,
    pub inputs: Vec<LibraryInput>,
}

/// An input a saved loop declares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryInput {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// The most entries one listing holds.
pub const LIBRARY_LIST_MAX: usize = 200;

/// Lists and keeps saved loops (PRO-9).
#[async_trait]
pub trait LoopLibrary: Send + Sync + std::fmt::Debug {
    /// The saved loops and templates this session may read whose name or
    /// description match `query` (all of them when it is blank), at most
    /// [`LIBRARY_LIST_MAX`].
    ///
    /// # Errors
    ///
    /// Why they could not be listed.
    async fn list(&self, query: &str) -> Result<Vec<LibraryEntry>, String>;

    /// Saves `bundle` under `name` as a new revision of it; earlier
    /// revisions stay (SAV-3). Answers where it is kept, in words.
    ///
    /// # Errors
    ///
    /// Why it was not saved.
    async fn save(&self, name: &str, bundle: &HarnessBundle) -> Result<String, String>;
}

/// Saved loops as directories: the project's `.agents/loops/<name>/` when
/// the project has an `.agents` directory, else the person's own
/// `.sven/loops/<name>/`. sven never creates `.agents/` (SL-SPEC-012 D-15).
#[derive(Debug, Clone)]
pub struct DirectoryLibrary {
    project: Option<PathBuf>,
    home: Option<PathBuf>,
}

impl DirectoryLibrary {
    #[must_use]
    pub fn new(project: Option<PathBuf>, home: Option<PathBuf>) -> Self {
        Self { project, home }
    }

    fn loops_dir(&self) -> Result<PathBuf, String> {
        if let Some(project) = &self.project {
            if project.join(".agents").is_dir() {
                return Ok(project.join(".agents/loops"));
            }
        }
        self.home
            .as_ref()
            .map(|home| home.join(".sven/loops"))
            .ok_or_else(|| {
                "there is no project `.agents` directory and no home directory to keep the loop in"
                    .to_string()
            })
    }
}

/// A saved loop's name: letters, digits, `-` and `_`.
///
/// # Errors
///
/// The rule, when `name` breaks it.
pub fn check_name(name: &str) -> Result<(), String> {
    if !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Ok(())
    } else {
        Err("a loop name has letters, digits, '-' and '_' only, at most 64 characters".into())
    }
}

#[async_trait]
impl LoopLibrary for DirectoryLibrary {
    async fn list(&self, query: &str) -> Result<Vec<LibraryEntry>, String> {
        let (project, query) = (self.project.clone(), query.to_string());
        tokio::task::spawn_blocking(move || listed(project.as_deref(), &query))
            .await
            .map_err(|e| e.to_string())
    }

    async fn save(&self, name: &str, bundle: &HarnessBundle) -> Result<String, String> {
        check_name(name)?;
        let dir = self.loops_dir()?.join(name);
        let bundle = bundle.clone();
        tokio::task::spawn_blocking(move || keep(&dir, &bundle))
            .await
            .map_err(|e| e.to_string())?
    }
}

fn listed(project: Option<&std::path::Path>, query: &str) -> Vec<LibraryEntry> {
    let loops = crate::catalog::discover(project, false).loops;
    let candidates: Vec<_> = loops.iter().map(sven_workspace::loop_candidate).collect();
    let generation = sven_catalog::resolve(candidates, &sven_catalog::Facts::default(), 0);
    let found: Vec<_> = if query.trim().is_empty() {
        generation.of_kind(sven_catalog::Kind::Loop).collect()
    } else {
        sven_catalog::search(&generation, sven_catalog::Kind::Loop, query)
    };
    found
        .iter()
        .take(LIBRARY_LIST_MAX)
        .map(|entry| LibraryEntry {
            name: entry.path.clone(),
            description: entry.description.clone(),
            origin: entry.origin.as_str().to_string(),
            inputs: loops
                .iter()
                .rev()
                .find(|l| l.name == entry.path && l.origin.catalog() == entry.origin)
                .and_then(sven_workspace::LoopInfo::document)
                .map(|document| declared_inputs(&document))
                .unwrap_or_default(),
        })
        .collect()
}

/// The inputs a harness document declares, read without compiling it.
fn declared_inputs(document: &str) -> Vec<LibraryInput> {
    let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(document) else {
        return Vec::new();
    };
    let Some(inputs) = value.get("inputs").and_then(serde_yaml::Value::as_mapping) else {
        return Vec::new();
    };
    let text = |declared: &serde_yaml::Value, key: &str| {
        declared
            .get(key)
            .and_then(serde_yaml::Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    inputs
        .iter()
        .filter_map(|(name, declared)| {
            Some(LibraryInput {
                name: name.as_str()?.to_string(),
                description: text(declared, "description"),
                kind: text(declared, "type"),
            })
        })
        .collect()
}

fn keep(dir: &std::path::Path, bundle: &HarnessBundle) -> Result<String, String> {
    let io = |e: std::io::Error| format!("{}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(io)?;
    let main = dir.join(sven_workspace::loops::LOOP_DOCUMENT);
    let mut revision = 1;
    if let Ok(previous) = std::fs::read_to_string(&main) {
        if previous == bundle.document {
            return Ok(format!("{} holds this revision already", dir.display()));
        }
        let kept = dir.join("revisions");
        std::fs::create_dir_all(&kept).map_err(io)?;
        let count = std::fs::read_dir(&kept).map_err(io)?.count();
        revision = count as u64 + 2;
        std::fs::write(kept.join(format!("{:04}.yaml", count + 1)), previous).map_err(io)?;
    }
    std::fs::write(&main, &bundle.document).map_err(io)?;
    for (path, text) in &bundle.imports {
        let target = dir.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(io)?;
        }
        std::fs::write(target, text).map_err(io)?;
    }
    Ok(format!("saved revision {revision} in {}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(text: &str) -> HarnessBundle {
        HarnessBundle {
            document: text.into(),
            ..HarnessBundle::default()
        }
    }

    #[tokio::test]
    async fn a_save_goes_to_the_projects_agents_directory_and_keeps_earlier_revisions() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".agents")).unwrap();
        let library = DirectoryLibrary::new(Some(project.path().into()), None);
        let first = library.save("mine", &bundle("name: a\n")).await.unwrap();
        assert!(first.contains("revision 1"), "{first}");
        let second = library.save("mine", &bundle("name: b\n")).await.unwrap();
        assert!(second.contains("revision 2"), "{second}");
        let dir = project.path().join(".agents/loops/mine");
        assert_eq!(
            std::fs::read_to_string(dir.join("harness.yaml")).unwrap(),
            "name: b\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("revisions/0001.yaml")).unwrap(),
            "name: a\n"
        );
        let same = library.save("mine", &bundle("name: b\n")).await.unwrap();
        assert!(same.contains("already"), "{same}");
    }

    #[tokio::test]
    async fn a_listing_names_each_saved_loop_with_its_description_and_inputs() {
        let project = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".agents")).unwrap();
        let library = DirectoryLibrary::new(Some(project.path().into()), None);
        let document = "name: tidy\ndescription: Tidy the module\ninputs:\n  module: { type: string, description: \"Which module\" }\n";
        library.save("tidy", &bundle(document)).await.unwrap();
        let all = library.list("").await.unwrap();
        let tidy = all.iter().find(|e| e.name == "tidy").expect("listed");
        assert_eq!(tidy.description, "Tidy the module");
        assert_eq!(
            tidy.inputs,
            [LibraryInput {
                name: "module".into(),
                description: "Which module".into(),
                kind: "string".into()
            }]
        );
        assert!(library.list("zzz-no-such-loop").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn without_an_agents_directory_the_person_s_own_directory_is_used_and_agents_is_not_made()
    {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let library = DirectoryLibrary::new(Some(project.path().into()), Some(home.path().into()));
        library.save("mine", &bundle("name: a\n")).await.unwrap();
        assert!(home.path().join(".sven/loops/mine/harness.yaml").is_file());
        assert!(!project.path().join(".agents").exists());
        assert!(library.save("../x", &bundle("")).await.is_err());
    }
}
