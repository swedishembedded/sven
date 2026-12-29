// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works in any pane, for its clients. If your team needs expertise in
// extensible terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! Changes the library asks for: renames, labels, archives and removals of
//! saved conversations and of the server's, off the drawing task.

use super::*;

impl App {
    /// Changes saved conversations: an open one is renamed and labelled in
    /// the terminal at once, so its next save keeps the change; the files
    /// are written off the drawing task.
    pub(super) fn change_library(&mut self, request: LibraryRequest) {
        // A conversation of the server has no file here: it changes where it is kept (TUI-26).
        let touched: Vec<&crate::windows::view::Saved> = match &request {
            LibraryRequest::Rename { entry, .. } | LibraryRequest::Fork { entry } => vec![entry],
            LibraryRequest::Label { targets, .. }
            | LibraryRequest::Delete { targets }
            | LibraryRequest::Archive { targets, .. } => targets.iter().collect(),
        };
        // Only a conversation of a server has an archive (ARC-3): the
        // server's list is the state.
        if let LibraryRequest::Archive { targets, archived } = &request {
            self.archive_on_server(targets, *archived);
            return;
        }
        if touched.iter().any(|t| t.path.as_os_str().is_empty()) {
            self.ui.push_toast(crate::ui::toast::Toast::info(
                "a conversation of the server is renamed, labelled, forked and deleted in the web app",
            ));
            return;
        }
        let open = |id: &str| sven_session_store::SessionId::from_string(id.to_string());
        match &request {
            LibraryRequest::Rename { entry, title } if !entry.legacy => {
                if let Some(session) = self.sessions.get_mut(&open(&entry.id)) {
                    session.title.clone_from(title);
                }
            }
            LibraryRequest::Label {
                targets,
                labels,
                bulk,
            } => {
                for target in targets.iter().filter(|t| !t.legacy) {
                    if let Some(session) = self.sessions.get_mut(&open(&target.id)) {
                        session.labels =
                            crate::app::library::labels_after(&session.labels, labels, *bulk);
                    }
                }
            }
            _ => {}
        }
        let open_ids: std::collections::HashSet<String> = self
            .sessions
            .display_order
            .iter()
            .map(|id| id.as_str().to_string())
            .collect();
        self.background
            .spawn(move || Answer::Library(crate::app::library::carry_out(request, &open_ids)));
    }

    /// Archives the conversations of the server among `targets`, or takes
    /// them out of the archive, and lists the server's again for the library.
    /// A conversation that lives only here has no archive; the toast says so.
    fn archive_on_server(&mut self, targets: &[crate::windows::view::Saved], archived: bool) {
        use crate::ui::toast::Toast;
        let ids: Vec<String> = targets
            .iter()
            .filter(|t| t.path.as_os_str().is_empty())
            .map(|t| t.id.clone())
            .collect();
        let Some(server) = self
            .service_conversations
            .clone()
            .filter(|_| !ids.is_empty())
        else {
            self.ui.push_toast(Toast::info(
                "only a conversation of the server can be archived; this one lives here only",
            ));
            return;
        };
        let Some(toast_tx) = self.toast_tx.clone() else {
            return;
        };
        let pane = self.focused_pane();
        self.background.sent += 1;
        let generation = self.background.sent;
        self.background.newest.insert((pane, "service"), generation);
        self.background.spawn_async(async move {
            let mut failed = None;
            for id in &ids {
                if let Err(why) = server.archive(id, archived).await {
                    failed = Some(why);
                    break;
                }
            }
            let toast = match &failed {
                Some(why) => Toast::error(format!("not archived: {why}")),
                None if archived => Toast::success("archived: it shows under all chats"),
                None => Toast::success("out of the archive"),
            };
            let _ = toast_tx.send(toast).await;
            // The server's list as it stands now: the library shows it.
            let listed = server.list().await.map(|all| {
                all.into_iter()
                    .map(crate::app::service_conversations::library_entry)
                    .collect()
            });
            Answer::Loaded {
                pane,
                kind: "service",
                generation,
                answer: Loaded::Service(listed),
            }
        });
    }
}
