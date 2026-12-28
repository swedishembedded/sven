// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Every conversation kept on this machine as one ATIF trajectory file each,
//! for offline data processing (`sven export`): the sessions sven saved, and
//! the legacy chats that were never migrated, converted the way
//! [`crate::migrate_legacy_chats`] converts them.
//!
//! An export is a snapshot: a file it wrote before for the same conversation
//! is replaced. The session store itself is only read. A conversation that
//! cannot be read is reported and the others are still exported.
//!
//! Swedish Embedded AB implements solutions for getting agent conversations
//! out of tools and into data pipelines for its clients. If your team needs
//! expertise in agent trajectory data then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use anyhow::{bail, Context, Result};

use crate::chat_document;
use crate::trace_session::{import_legacy_chat_document, session_dir};

/// What an export did, by conversation id (the stored file's name).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ExportSummary {
    /// Written to the destination, sorted.
    pub exported: Vec<String>,
    /// Not written, each with why, sorted.
    pub failed: Vec<(String, String)>,
}

/// Export every local conversation into `dest` as `<id>.json`.
pub fn export_sessions(dest: &Path) -> Result<ExportSummary> {
    export_sessions_between(&session_dir(), &chat_document::chat_dir(), dest)
}

/// [`export_sessions`] with the store's directories given, so it is testable
/// without the real data directory.
pub fn export_sessions_between(
    session_dir: &Path,
    chat_dir: &Path,
    dest: &Path,
) -> Result<ExportSummary> {
    fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    if session_dir.exists() && same_dir(session_dir, dest)? {
        bail!(
            "{} is where sven keeps its sessions; export to another directory",
            dest.display()
        );
    }
    let mut summary = ExportSummary::default();
    let native = files_with(session_dir, "json")?;
    for id in &native {
        let source = session_dir.join(format!("{id}.json"));
        let result =
            crate::trace_session::load_session_from(&source).and_then(|t| write(dest, id, &t));
        record(&mut summary, id, result);
    }
    for id in files_with(chat_dir, "yaml")?.difference(&native) {
        let result = chat_document::load_chat_from(&chat_dir.join(format!("{id}.yaml")))
            .and_then(|doc| write(dest, id, &import_legacy_chat_document(&doc)));
        record(&mut summary, id, result);
    }
    summary.exported.sort();
    summary.failed.sort();
    Ok(summary)
}

/// Writes the conversation `id` as one ATIF trajectory to `file`, made as
/// [`export_sessions`] makes it: from its session, else from its legacy
/// chat.
///
/// # Errors
///
/// No conversation `id` is kept, it cannot be read, or `file` cannot be
/// written.
pub fn export_session_to(id: &str, file: &Path) -> Result<()> {
    export_session_between(&session_dir(), &chat_document::chat_dir(), id, file)
}

/// [`export_session_to`] with the store's directories given.
pub fn export_session_between(
    session_dir: &Path,
    chat_dir: &Path,
    id: &str,
    file: &Path,
) -> Result<()> {
    let native = session_dir.join(format!("{id}.json"));
    let trajectory = if native.is_file() {
        crate::trace_session::load_session_from(&native)?
    } else {
        let legacy = chat_dir.join(format!("{id}.yaml"));
        if !legacy.is_file() {
            bail!("no conversation {id} is kept here");
        }
        import_legacy_chat_document(&chat_document::load_chat_from(&legacy)?)
    };
    Ok(atif::persist::write_trajectory(file, &trajectory)?)
}

fn write(dest: &Path, id: &str, trajectory: &atif::Trajectory) -> Result<()> {
    Ok(atif::persist::write_trajectory(
        &dest.join(format!("{id}.json")),
        trajectory,
    )?)
}

fn record(summary: &mut ExportSummary, id: &str, result: Result<()>) {
    match result {
        Ok(()) => summary.exported.push(id.to_string()),
        Err(e) => summary.failed.push((id.to_string(), format!("{e:#}"))),
    }
}

/// The names (without extension) of `dir`'s files ending in `.<extension>`;
/// none when `dir` does not exist.
fn files_with(dir: &Path, extension: &str) -> Result<BTreeSet<String>> {
    if !dir.exists() {
        return Ok(BTreeSet::new());
    }
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() && path.extension().and_then(|e| e.to_str()) == Some(extension) {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                names.insert(stem.to_string());
            }
        }
    }
    Ok(names)
}

fn same_dir(a: &Path, b: &Path) -> Result<bool> {
    let canonical = |p: &Path| {
        p.canonicalize()
            .with_context(|| format!("resolving {}", p.display()))
    };
    Ok(canonical(a)? == canonical(b)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_document::{ChatDocument, TurnRecord};

    fn chat(title: &str, question: &str) -> ChatDocument {
        let mut doc = ChatDocument::new(title);
        doc.turns = vec![
            TurnRecord::User {
                content: question.to_string(),
            },
            TurnRecord::Assistant {
                content: "Done.".to_string(),
            },
        ];
        doc
    }

    fn user_text(path: &Path) -> String {
        let (trajectory, _) = atif::persist::read_trajectory_with_fingerprint(path).unwrap();
        serde_json::to_value(&trajectory.steps[0]).unwrap()["message"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    struct Store {
        sessions: tempfile::TempDir,
        chats: tempfile::TempDir,
        dest: tempfile::TempDir,
    }

    impl Store {
        fn new() -> Self {
            Self {
                sessions: tempfile::tempdir().unwrap(),
                chats: tempfile::tempdir().unwrap(),
                dest: tempfile::tempdir().unwrap(),
            }
        }

        fn save(&self, doc: &ChatDocument) {
            let path = self.sessions.path().join(format!("{}.json", doc.id));
            atif::persist::write_trajectory(&path, &import_legacy_chat_document(doc)).unwrap();
        }

        fn save_legacy(&self, doc: &ChatDocument) {
            let yaml = serde_yaml::to_string(doc).unwrap();
            fs::write(self.chats.path().join(format!("{}.yaml", doc.id)), yaml).unwrap();
        }

        fn export(&self) -> Result<ExportSummary> {
            export_sessions_between(self.sessions.path(), self.chats.path(), self.dest.path())
        }
    }

    /// One conversation exported to a file is the same trajectory as in the
    /// export of every conversation.
    #[test]
    fn one_conversation_exports_as_in_the_whole_export() {
        let store = Store::new();
        let saved = chat("saved", "first question");
        let legacy = chat("legacy", "older question");
        store.save(&saved);
        store.save_legacy(&legacy);
        store.export().unwrap();
        for doc in [&saved, &legacy] {
            let one = store.dest.path().join(format!("one-{}.atif.json", doc.id));
            export_session_between(
                store.sessions.path(),
                store.chats.path(),
                &doc.id.to_string(),
                &one,
            )
            .unwrap();
            let whole = store.dest.path().join(format!("{}.json", doc.id));
            assert_eq!(fs::read(&one).unwrap(), fs::read(&whole).unwrap());
        }
        let missing = store.dest.path().join("missing.json");
        assert!(export_session_between(
            store.sessions.path(),
            store.chats.path(),
            "nope",
            &missing
        )
        .is_err());
    }

    #[test]
    fn every_saved_and_legacy_conversation_becomes_one_trajectory() {
        let store = Store::new();
        let saved = chat("saved", "first question");
        let legacy = chat("legacy", "older question");
        // A legacy chat that was migrated is exported once, from the session.
        let migrated = chat("migrated", "as migrated");
        store.save(&saved);
        store.save_legacy(&legacy);
        store.save(&migrated);
        store.save_legacy(&chat_with_id(&migrated, "as left in yaml"));
        let stale = store.chats.path().join(format!("{}.yaml", migrated.id));

        let summary = store.export().unwrap();

        let mut ids = vec![
            saved.id.to_string(),
            legacy.id.to_string(),
            migrated.id.to_string(),
        ];
        ids.sort();
        assert_eq!(
            summary,
            ExportSummary {
                exported: ids,
                failed: vec![]
            }
        );
        let file = |doc: &ChatDocument| store.dest.path().join(format!("{}.json", doc.id));
        assert_eq!(user_text(&file(&saved)), "first question");
        assert_eq!(user_text(&file(&legacy)), "older question");
        assert_eq!(user_text(&file(&migrated)), "as migrated");
        // The store is only read.
        assert!(stale.exists());
    }

    #[test]
    fn a_conversation_that_cannot_be_read_is_reported_and_the_rest_exported() {
        let store = Store::new();
        let good = chat("good", "readable");
        store.save(&good);
        fs::write(store.sessions.path().join("broken.json"), "{ not atif").unwrap();

        let summary = store.export().unwrap();

        assert_eq!(summary.exported, vec![good.id.to_string()]);
        assert_eq!(summary.failed.len(), 1);
        assert_eq!(summary.failed[0].0, "broken");
        assert!(!store.dest.path().join("broken.json").exists());
    }

    #[test]
    fn exporting_again_replaces_the_earlier_snapshot() {
        let store = Store::new();
        let doc = chat("one", "before");
        store.save(&doc);
        store.export().unwrap();
        store.save(&chat_with_id(&doc, "after"));

        store.export().unwrap();

        let file = store.dest.path().join(format!("{}.json", doc.id));
        assert_eq!(user_text(&file), "after");
    }

    fn chat_with_id(doc: &ChatDocument, question: &str) -> ChatDocument {
        let mut changed = chat(&doc.title, question);
        changed.id = doc.id.clone();
        changed
    }

    #[test]
    fn the_session_directory_itself_is_refused_as_destination() {
        let store = Store::new();
        store.save(&chat("one", "q"));

        let error = export_sessions_between(
            store.sessions.path(),
            store.chats.path(),
            store.sessions.path(),
        )
        .unwrap_err();

        assert!(error.to_string().contains("where sven keeps its sessions"));
    }
}
