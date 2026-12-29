// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements tools that keep many agent conversations
// manageable for its clients. If your team needs expertise in agent session
// stores then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What the session library (`views/library.rs`, SL-SPEC-004 TUI-13 to
//! TUI-16) reads from and writes to the store, off the drawing task: the
//! list of saved conversations, a conversation's preview, and renaming,
//! labelling, forking and deleting saved conversations, one or many. An
//! open conversation is renamed and labelled in the terminal too (by the
//! drawing task, `view_host.rs`), so its next save keeps the change; it is
//! not deleted while open.

use std::collections::HashSet;

use sven_session_store::library;

use crate::windows::view::{LibraryRequest, Saved};

/// How many saved conversations the library lists.
const LISTED: usize = 200;

/// The saved conversations, newest first. It reads the store's headers.
pub(crate) fn list() -> Vec<sven_session_store::UnifiedSessionEntry> {
    sven_session_store::list_all_sessions(Some(LISTED)).unwrap_or_default()
}

/// What a saved conversation's file says beyond its row: its goal and its
/// latest words. It reads the whole file.
pub(crate) fn preview_of(entry: &sven_session_store::UnifiedSessionEntry) -> Vec<String> {
    let mut lines = Vec::new();
    let Ok(trajectory) = sven_session_store::load_session_from(&entry.path) else {
        return lines;
    };
    if let Some(goal) = sven_session_store::read_goal(&trajectory) {
        lines.push(format!("goal: {} ({:?})", goal.objective, goal.status));
    }
    let latest = sven_session_store::steps_to_messages(&trajectory.steps)
        .iter()
        .rev()
        .find_map(|m| {
            m.as_text()
                .filter(|t| !t.trim().is_empty())
                .map(str::to_string)
        });
    if let Some(text) = latest {
        lines.push(String::new());
        lines.push("latest:".into());
        lines.extend(text.lines().take(8).map(str::to_string));
    }
    lines
}

/// Changes a saved conversation's metadata in its file.
fn change(
    entry: &Saved,
    change: &dyn Fn(&mut sven_session_store::SvenSessionMeta),
) -> Result<(), String> {
    if entry.legacy {
        return Err("a session saved in the old format is changed once it is reopened".into());
    }
    library::update_meta(&entry.path, |m| change(m)).map_err(|e| e.to_string())
}

/// The labels a conversation gets: `wanted`, or with `bulk` its own and
/// `wanted` together.
pub(crate) fn labels_after(own: &[String], wanted: &[String], bulk: bool) -> Vec<String> {
    if bulk {
        library::normalise_labels(&own.iter().chain(wanted).collect::<Vec<_>>())
    } else {
        wanted.to_vec()
    }
}

/// Carries out `request` on the store and says what was done, or why not.
/// A conversation in `open` is not deleted. It writes files: call it off
/// the drawing task.
pub(crate) fn carry_out(request: LibraryRequest, open: &HashSet<String>) -> Result<String, String> {
    match request {
        LibraryRequest::Rename { entry, title } => {
            change(&entry, &|m| m.title.clone_from(&title)).map(|()| format!("renamed to {title}"))
        }
        LibraryRequest::Label {
            targets,
            labels,
            bulk,
        } => {
            let failed = targets
                .iter()
                .filter_map(|t| {
                    change(t, &|m| m.labels = labels_after(&m.labels, &labels, bulk)).err()
                })
                .next();
            match failed {
                None => Ok(format!("labelled {} conversations", targets.len())),
                Some(e) => Err(e),
            }
        }
        LibraryRequest::Fork { entry } => {
            if entry.legacy {
                return Err(
                    "a session saved in the old format is forked once it is reopened".into(),
                );
            }
            library::fork_session(&entry.path)
                .map(|_| format!("forked {}", entry.title))
                .map_err(|e| e.to_string())
        }
        // A conversation kept here has no archive: the application routes an
        // archive to the server (ARC-3), and never reaches this.
        LibraryRequest::Archive { .. } => {
            Err("only a conversation of the server can be archived".into())
        }
        LibraryRequest::Delete { targets } => {
            let mut deleted = 0;
            let mut refused = None;
            for target in targets {
                if open.contains(&target.id) {
                    refused =
                        Some("an open conversation is not deleted; close it first".to_string());
                    continue;
                }
                match library::delete_session(&target.id) {
                    Ok(()) => deleted += 1,
                    Err(e) => refused = Some(e.to_string()),
                }
            }
            match refused {
                Some(why) if deleted == 0 => Err(why),
                Some(why) => Ok(format!("deleted {deleted}; {why}")),
                None => Ok(format!("deleted {deleted}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::App;
    use crate::keys::Action;
    use sven_session_store::SvenSessionMeta;

    fn save(title: &str) -> String {
        let id = sven_session_store::new_session_id();
        let mut t = atif::Trajectory::new(
            sven_session_store::ATIF_SCHEMA_VERSION,
            sven_session_store::default_agent_profile(),
        );
        t.session_id = Some(id.clone());
        SvenSessionMeta::new(title).apply_to_trajectory(&mut t);
        std::fs::create_dir_all(sven_session_store::trace_session::session_dir()).unwrap();
        atif::persist::write_trajectory_atomic(&sven_session_store::session_path(&id), &t, None)
            .unwrap();
        id
    }

    /// A key map action on the library, and whatever it sent off the
    /// drawing task, answered.
    async fn act(app: &mut App, action: Action) {
        app.view_action(action).await;
        app.settle_background().await;
    }

    async fn type_in(app: &mut App, text: &str) {
        for c in text.chars() {
            act(app, Action::InputChar(c)).await;
        }
        act(app, Action::ModalConfirm).await;
    }

    /// The saved conversations whose title holds `marker`.
    fn saved_with(marker: &str) -> usize {
        super::list()
            .iter()
            .filter(|e| e.title.contains(marker))
            .count()
    }

    /// TUI-15, TUI-16: search narrows the library; label, rename and fork
    /// change the saved conversations; delete asks, then removes the marked
    /// ones. The store is read and written off the drawing task.
    #[tokio::test]
    async fn the_library_searches_labels_renames_forks_and_deletes() {
        let (mut app, _rx) = App::for_testing();
        let marker = sven_session_store::new_session_id();
        let a = save(&format!("harbour {marker}"));
        save(&format!("release {marker}"));
        app.dispatch_action(Action::OpenLibrary).await;
        app.settle_background().await;
        assert!(
            app.screen_text(200, 40)
                .contains(&format!("release {marker}")),
            "listed"
        );

        act(&mut app, Action::LibrarySearch).await;
        type_in(&mut app, &format!("harbour {marker}")).await;
        assert!(
            !app.screen_text(200, 40)
                .contains(&format!("release {marker}")),
            "the search narrows it"
        );

        act(&mut app, Action::LibraryLabel).await;
        type_in(&mut app, "Pilot, ci").await;
        act(&mut app, Action::LibraryRename).await;
        for _ in 0..80 {
            act(&mut app, Action::InputBackspace).await;
        }
        type_in(&mut app, &format!("port {marker}")).await;
        let saved = |id: &str| {
            SvenSessionMeta::from_trajectory(
                &sven_session_store::load_session_from(&sven_session_store::session_path(id))
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(saved(&a).labels, ["pilot", "ci"]);
        assert_eq!(saved(&a).title, format!("port {marker}"));

        // Searching for the marker alone keeps all of them.
        act(&mut app, Action::LibrarySearch).await;
        for _ in 0..80 {
            act(&mut app, Action::InputBackspace).await;
        }
        type_in(&mut app, &marker).await;
        act(&mut app, Action::LibraryFork).await;
        assert_eq!(saved_with(&marker), 3);

        for _ in 0..3 {
            act(&mut app, Action::LibraryMark).await;
        }
        act(&mut app, Action::LibraryDelete).await;
        type_in(&mut app, "n").await;
        assert_eq!(saved_with(&marker), 3, "anything but y deletes nothing");
        act(&mut app, Action::LibraryDelete).await;
        type_in(&mut app, "y").await;
        assert_eq!(saved_with(&marker), 0);
        let rows = app
            .view_named("library")
            .map(|v| v.probe())
            .unwrap_or_default();
        assert!(
            !rows.iter().any(|t| t.contains(&marker)),
            "the library reads the store again: {rows:?}"
        );
        assert!(!sven_session_store::session_path(&a).exists());
    }
}
