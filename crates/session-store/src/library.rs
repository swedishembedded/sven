// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements tools that keep many agent conversations
// manageable for its clients. If your team needs expertise in agent session
// stores then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What the session library does to local sessions (SL-SPEC-004 TUI-16):
//! labels, bounded and normalised, and deleting a session with its journal,
//! confined to the session store's own directories.

use std::path::Path;

use anyhow::{bail, Result};

/// How many labels a session keeps.
pub const MAX_LABELS: usize = 16;
/// How long one label may be, in characters.
pub const MAX_LABEL_CHARS: usize = 40;

/// The labels `wanted` as a session keeps them: trimmed, lowercased, empty
/// ones dropped, each cut to [`MAX_LABEL_CHARS`], duplicates dropped, in the
/// order first given, at most [`MAX_LABELS`].
#[must_use]
pub fn normalise_labels<S: AsRef<str>>(wanted: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for label in wanted {
        let label: String = label
            .as_ref()
            .trim()
            .to_lowercase()
            .chars()
            .take(MAX_LABEL_CHARS)
            .collect();
        if !label.is_empty() && !out.contains(&label) && out.len() < MAX_LABELS {
            out.push(label);
        }
    }
    out
}

/// Whether `id` can name a session file: no path separators, no `..`, not
/// empty.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\']) && !id.contains('\0')
}

/// Deletes the local session `id` under `sessions` (its `<id>.json`) and
/// its journal under `journals` (`<id>/`). A session that is already gone
/// is no error. An id that could name a path outside them is refused.
///
/// # Errors
///
/// The id is not a session id, or a file cannot be removed.
pub fn delete_session_in(sessions: &Path, journals: &Path, id: &str) -> Result<()> {
    if !valid_id(id) {
        bail!("`{id}` is not a session id");
    }
    match std::fs::remove_file(sessions.join(format!("{id}.json"))) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    match std::fs::remove_dir_all(journals.join(id)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// [`delete_session_in`] the store's own directories.
///
/// # Errors
///
/// As [`delete_session_in`].
pub fn delete_session(id: &str) -> Result<()> {
    use crate::trace_session::{journal_dir, session_dir};
    delete_session_in(&session_dir(), &journal_dir(), id)
}

/// Changes the metadata of the session saved at `path` with `change`, and
/// writes it back atomically, refusing when the file changed since it was
/// read. A session without metadata gets fresh metadata first.
///
/// # Errors
///
/// The file cannot be read or written, or changed under the edit.
pub fn update_meta(path: &Path, change: impl FnOnce(&mut crate::SvenSessionMeta)) -> Result<()> {
    let (mut trajectory, fingerprint) = atif::persist::read_trajectory_with_fingerprint(path)?;
    let mut meta = crate::SvenSessionMeta::from_trajectory(&trajectory)
        .unwrap_or_else(|| crate::SvenSessionMeta::new("Untitled"));
    change(&mut meta);
    meta.apply_to_trajectory(&mut trajectory);
    atif::persist::write_trajectory_atomic(path, &trajectory, Some(&fingerprint))?;
    Ok(())
}

/// A copy of the session saved at `path` as a new session in `dir`, with
/// its history, titled `<title> (fork)`, started from the original's
/// origin. Returns the new session's id.
///
/// # Errors
///
/// The file cannot be read, or the copy cannot be written.
pub fn fork_session_in(dir: &Path, path: &Path) -> Result<String> {
    let mut trajectory = crate::load_session_from(path)?;
    let id = crate::trace_session::new_session_id();
    trajectory.session_id = Some(id.clone());
    let mut meta = crate::SvenSessionMeta::from_trajectory(&trajectory)
        .unwrap_or_else(|| crate::SvenSessionMeta::new("Untitled"));
    meta.title = format!("{} (fork)", meta.title);
    let now = chrono::Utc::now();
    meta.created_at = now;
    meta.updated_at = now;
    meta.parent_session_id = None;
    meta.apply_to_trajectory(&mut trajectory);
    std::fs::create_dir_all(dir)?;
    atif::persist::write_trajectory_atomic(&dir.join(format!("{id}.json")), &trajectory, None)?;
    Ok(id)
}

/// [`fork_session_in`] the store's own directory.
///
/// # Errors
///
/// As [`fork_session_in`].
pub fn fork_session(path: &Path) -> Result<String> {
    fork_session_in(&crate::trace_session::session_dir(), path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_normalised_and_bounded() {
        let long = "x".repeat(60);
        let many: Vec<String> = (0..30).map(|i| format!("l{i}")).collect();
        assert_eq!(
            normalise_labels(&[" Nightly ", "nightly", "", "CI", long.as_str()]),
            vec![
                "nightly".to_string(),
                "ci".to_string(),
                "x".repeat(MAX_LABEL_CHARS)
            ]
        );
        assert_eq!(normalise_labels(&many).len(), MAX_LABELS);
    }

    /// TUI-16: delete removes the session and its journal and nothing
    /// else; an id that names a path is refused.
    #[test]
    fn delete_removes_the_session_and_its_journal_only() {
        let dir = tempfile::tempdir().unwrap();
        let (sessions, journals) = (dir.path().join("s"), dir.path().join("j"));
        std::fs::create_dir_all(journals.join("a")).unwrap();
        std::fs::create_dir_all(&sessions).unwrap();
        std::fs::write(sessions.join("a.json"), "{}").unwrap();
        std::fs::write(sessions.join("b.json"), "{}").unwrap();
        std::fs::write(journals.join("a").join("entries"), "x").unwrap();

        delete_session_in(&sessions, &journals, "a").unwrap();
        assert!(!sessions.join("a.json").exists());
        assert!(!journals.join("a").exists());
        assert!(sessions.join("b.json").exists());
        delete_session_in(&sessions, &journals, "a").unwrap();
        for bad in ["", "..", "../b", "x/y"] {
            assert!(
                delete_session_in(&sessions, &journals, bad).is_err(),
                "{bad}"
            );
        }
        assert!(sessions.join("b.json").exists());
    }
}

#[cfg(test)]
mod meta_tests {
    use super::*;

    fn saved(dir: &Path, title: &str) -> std::path::PathBuf {
        let mut t =
            atif::Trajectory::new(crate::ATIF_SCHEMA_VERSION, crate::default_agent_profile());
        t.session_id = Some("s1".into());
        SvenSessionMeta::new(title).apply_to_trajectory(&mut t);
        let path = dir.join("s1.json");
        atif::persist::write_trajectory_atomic(&path, &t, None).unwrap();
        path
    }

    /// TUI-16: rename and label change the saved metadata; a fork is a new
    /// session with the history and a title that says so.
    #[test]
    fn rename_label_and_fork_a_saved_session() {
        let dir = tempfile::tempdir().unwrap();
        let path = saved(dir.path(), "Port check");
        update_meta(&path, |m| {
            m.title = "Harbour port".into();
            m.labels = normalise_labels(&["Pilot"]);
        })
        .unwrap();
        let meta =
            SvenSessionMeta::from_trajectory(&crate::load_session_from(&path).unwrap()).unwrap();
        assert_eq!(
            (meta.title.as_str(), meta.labels.as_slice()),
            ("Harbour port", &["pilot".to_string()][..])
        );

        let id = fork_session_in(dir.path(), &path).unwrap();
        let fork = crate::load_session_from(&dir.path().join(format!("{id}.json"))).unwrap();
        assert_eq!(fork.session_id.as_deref(), Some(id.as_str()));
        assert_eq!(
            SvenSessionMeta::from_trajectory(&fork).unwrap().title,
            "Harbour port (fork)"
        );
    }

    use crate::SvenSessionMeta;

    /// TUI-14: a session keeps its origin and labels in its metadata, and
    /// metadata written before they existed still reads.
    #[test]
    fn origin_and_labels_round_trip_and_older_metadata_reads() {
        let mut meta = SvenSessionMeta::new("t");
        meta.origin = Some("headless".into());
        meta.labels = vec!["nightly".into()];
        let mut trajectory =
            atif::Trajectory::new(crate::ATIF_SCHEMA_VERSION, crate::default_agent_profile());
        meta.apply_to_trajectory(&mut trajectory);
        let back = SvenSessionMeta::from_trajectory(&trajectory).unwrap();
        assert_eq!(back.origin.as_deref(), Some("headless"));
        assert_eq!(back.labels, ["nightly"]);

        let older: SvenSessionMeta = serde_json::from_value(serde_json::json!({
            "title": "old",
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        assert!(older.origin.is_none() && older.labels.is_empty());
    }
}
