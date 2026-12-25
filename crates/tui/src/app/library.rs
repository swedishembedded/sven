// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements tools that keep many agent conversations
// manageable for its clients. If your team needs expertise in agent session
// stores then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The session library's behaviour (SL-SPEC-004 TUI-13 to TUI-16): opening,
//! moving, searching, filtering, marking, and renaming, labelling, forking
//! and deleting saved conversations, one or many. An open conversation is
//! renamed and labelled in the terminal too, so its next save keeps the
//! change; it is not deleted while open.

use sven_session_store::library;

use super::App;
use crate::keys::Action;
use crate::ui::session_picker::{Prompt, PromptKind};
use crate::ui::toast::Toast;

/// How many saved conversations the library lists.
const LISTED: usize = 200;

impl App {
    /// Opens the library over everything.
    pub(crate) fn open_session_picker(&mut self) {
        // Header-only reads (`list_sessions`'s doc comment), so this stays
        // synchronous unlike e.g. the MCP-status fetch.
        self.ui.session_picker_entries =
            sven_session_store::list_all_sessions(Some(LISTED)).unwrap_or_default();
        self.ui.session_picker_state = crate::ui::SessionPickerState::default();
        self.ui.session_picker_state.needs_you = self
            .models
            .iter()
            .filter(|(_, m)| !m.snapshot().attention.is_empty())
            .map(|(id, _)| id.as_str().to_string())
            .collect();
        self.ui.show_help = false;
        self.ui.show_session_picker = true;
        self.refresh_library_preview();
    }

    /// The selected conversation's goal, latest words and what waits in it.
    fn refresh_library_preview(&mut self) {
        let state = &self.ui.session_picker_state;
        let Some(entry) = state.selected(&self.ui.session_picker_entries).cloned() else {
            self.ui.session_picker_state.preview.clear();
            return;
        };
        let mut lines = vec![entry.title.clone()];
        lines.extend(entry.working_directory.clone());
        if !entry.is_legacy {
            if let Ok(trajectory) = sven_session_store::load_session_from(&entry.path) {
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
            }
        }
        let id = sven_session_store::SessionId::from_string(entry.session_id.clone());
        if let Some(model) = self.models.get(&id) {
            let waiting = &model.snapshot().attention;
            if !waiting.is_empty() {
                lines.push(String::new());
                lines.push(format!("{} waiting:", waiting.len()));
                for a in waiting {
                    lines.push(format!("  {}", sven_interaction::attention_detail(a).0));
                }
            }
        }
        self.ui.session_picker_state.preview = lines;
    }

    /// The library's keys for its bottom line, from the key map.
    pub(crate) fn library_hint(&self) -> String {
        use crate::keymap::Scope;
        [
            (Action::SessionPickerSelect, "open"),
            (Action::LibrarySearch, "search"),
            (Action::LibraryFilter, "filter"),
            (Action::LibraryHere, "here"),
            (Action::LibraryMark, "mark"),
            (Action::LibraryRename, "rename"),
            (Action::LibraryLabel, "label"),
            (Action::LibraryFork, "fork"),
            (Action::LibraryDelete, "delete"),
            (Action::SessionPickerClose, "close"),
        ]
        .iter()
        .filter_map(|(a, what)| {
            self.keymap
                .keys_for(Scope::Picker, a)
                .map(|k| format!("{k} {what}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
    }

    /// A key map action while the library is open.
    pub(crate) async fn library_action(&mut self, action: Action) {
        if self.ui.session_picker_state.prompt.is_some() {
            self.library_prompt_action(action);
            return;
        }
        let entries = &self.ui.session_picker_entries;
        let state = &mut self.ui.session_picker_state;
        let shown = state.shown(entries).len();
        match action {
            Action::SessionPickerNext => state.select_next(shown),
            Action::SessionPickerPrev => state.select_prev(shown),
            Action::SessionPickerClose => self.ui.show_session_picker = false,
            Action::SessionPickerSelect => {
                let selected = state.selected(entries).cloned();
                self.ui.show_session_picker = false;
                if let Some(unified) = selected {
                    let id = self.sessions.ensure_registered(unified);
                    self.switch_session(id).await;
                }
                return;
            }
            Action::LibraryFilter => {
                state.filter = state.filter.next();
                state.list_state.select(Some(0));
            }
            Action::LibraryHere => {
                state.here = match state.here {
                    Some(_) => None,
                    None => sven_session_store::working_directory::current(),
                };
                state.list_state.select(Some(0));
            }
            Action::LibraryMark => {
                if let Some(id) = state.selected(entries).map(|e| e.session_id.clone()) {
                    if !state.marked.remove(&id) {
                        state.marked.insert(id);
                    }
                    state.select_next(shown);
                }
            }
            Action::LibrarySearch => {
                state.prompt = Some(Prompt {
                    kind: PromptKind::Search,
                    text: state.query.clone(),
                });
            }
            Action::LibraryRename => {
                if let Some(e) = state.selected(entries) {
                    let text = e.title.clone();
                    state.prompt = Some(Prompt {
                        kind: PromptKind::Rename,
                        text,
                    });
                }
            }
            Action::LibraryLabel => {
                let text = if state.marked.is_empty() {
                    state
                        .selected(entries)
                        .map(|e| e.labels.join(", "))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                state.prompt = Some(Prompt {
                    kind: PromptKind::Label,
                    text,
                });
            }
            Action::LibraryDelete => {
                if !state.targets(entries).is_empty() {
                    state.prompt = Some(Prompt {
                        kind: PromptKind::Delete,
                        text: String::new(),
                    });
                }
            }
            Action::LibraryFork => self.fork_selected(),
            _ => return,
        }
        self.refresh_library_preview();
    }

    /// A key while the person writes at the library's bottom line.
    fn library_prompt_action(&mut self, action: Action) {
        let state = &mut self.ui.session_picker_state;
        let Some(prompt) = state.prompt.as_mut() else {
            return;
        };
        match action {
            Action::InputChar(c) => prompt.text.push(c),
            Action::InputBackspace => {
                prompt.text.pop();
            }
            Action::ModalCancel => {
                if prompt.kind == PromptKind::Search {
                    state.query.clear();
                }
                state.prompt = None;
            }
            Action::ModalConfirm => {
                let Some(prompt) = state.prompt.take() else {
                    return;
                };
                match prompt.kind {
                    PromptKind::Search => {}
                    PromptKind::Rename => self.rename_selected(prompt.text.trim()),
                    PromptKind::Label => self.label_targets(&prompt.text),
                    PromptKind::Delete if prompt.text.trim().eq_ignore_ascii_case("y") => {
                        self.delete_targets();
                    }
                    PromptKind::Delete => {}
                }
            }
            _ => return,
        }
        if let Some(Prompt {
            kind: PromptKind::Search,
            text,
        }) = &self.ui.session_picker_state.prompt
        {
            let text = text.clone();
            self.ui.session_picker_state.query = text;
            self.ui.session_picker_state.list_state.select(Some(0));
        }
        self.refresh_library_preview();
    }

    /// Changes a saved conversation's metadata, and the open one's too.
    fn change_session(
        &mut self,
        id: &str,
        change: &dyn Fn(&mut sven_session_store::SvenSessionMeta),
    ) -> Result<(), String> {
        let Some(entry) = self
            .ui
            .session_picker_entries
            .iter()
            .find(|e| e.session_id == id)
            .cloned()
        else {
            return Err("it is no longer listed".into());
        };
        if entry.is_legacy {
            return Err("a session saved in the old format is changed once it is reopened".into());
        }
        library::update_meta(&entry.path, |m| change(m)).map_err(|e| e.to_string())?;
        let sid = sven_session_store::SessionId::from_string(id.to_string());
        if let Some(open) = self.sessions.get_mut(&sid) {
            let mut meta = sven_session_store::SvenSessionMeta::new(open.title.clone());
            meta.labels = open.labels.clone();
            change(&mut meta);
            open.title = meta.title;
            open.labels = meta.labels;
        }
        Ok(())
    }

    fn reload_entries(&mut self) {
        self.ui.session_picker_entries =
            sven_session_store::list_all_sessions(Some(LISTED)).unwrap_or_default();
        let shown = self
            .ui
            .session_picker_state
            .shown(&self.ui.session_picker_entries)
            .len();
        let state = &mut self.ui.session_picker_state;
        let at = state.list_state.selected().unwrap_or(0);
        state
            .list_state
            .select(Some(at.min(shown.saturating_sub(1))));
        state.marked.retain(|id| {
            self.ui
                .session_picker_entries
                .iter()
                .any(|e| &e.session_id == id)
        });
    }

    fn rename_selected(&mut self, title: &str) {
        if title.is_empty() {
            return;
        }
        let Some(id) = self
            .ui
            .session_picker_state
            .selected(&self.ui.session_picker_entries)
            .map(|e| e.session_id.clone())
        else {
            return;
        };
        let result = self.change_session(&id, &|m| m.title = title.to_string());
        self.library_outcome(result.map(|()| format!("renamed to {title}")));
        self.reload_entries();
    }

    fn label_targets(&mut self, text: &str) {
        let wanted: Vec<String> = library::normalise_labels(&text.split(',').collect::<Vec<_>>());
        let state = &self.ui.session_picker_state;
        let targets = state.targets(&self.ui.session_picker_entries);
        let bulk = !state.marked.is_empty();
        let mut failed = Vec::new();
        for id in &targets {
            let result = self.change_session(id, &|m| {
                m.labels = if bulk {
                    library::normalise_labels(&m.labels.iter().chain(&wanted).collect::<Vec<_>>())
                } else {
                    wanted.clone()
                };
            });
            if let Err(e) = result {
                failed.push(e);
            }
        }
        self.library_outcome(match failed.first() {
            None => Ok(format!("labelled {} conversations", targets.len())),
            Some(e) => Err(e.clone()),
        });
        self.reload_entries();
    }

    fn fork_selected(&mut self) {
        let Some(entry) = self
            .ui
            .session_picker_state
            .selected(&self.ui.session_picker_entries)
            .cloned()
        else {
            return;
        };
        let result = if entry.is_legacy {
            Err("a session saved in the old format is forked once it is reopened".into())
        } else {
            library::fork_session(&entry.path)
                .map(|_| format!("forked {}", entry.title))
                .map_err(|e| e.to_string())
        };
        self.library_outcome(result);
        self.reload_entries();
    }

    fn delete_targets(&mut self) {
        let targets = self
            .ui
            .session_picker_state
            .targets(&self.ui.session_picker_entries);
        let mut deleted = 0;
        let mut refused = None;
        for id in targets {
            let sid = sven_session_store::SessionId::from_string(id.clone());
            if self.sessions.get(&sid).is_some() {
                refused = Some("an open conversation is not deleted; close it first".to_string());
                continue;
            }
            match library::delete_session(&id) {
                Ok(()) => deleted += 1,
                Err(e) => refused = Some(e.to_string()),
            }
        }
        self.ui.session_picker_state.marked.clear();
        self.library_outcome(match refused {
            Some(why) if deleted == 0 => Err(why),
            Some(why) => Ok(format!("deleted {deleted}; {why}")),
            None => Ok(format!("deleted {deleted}")),
        });
        self.reload_entries();
    }

    fn library_outcome(&mut self, result: Result<String, String>) {
        self.ui.push_toast(match result {
            Ok(done) => Toast::info(done),
            Err(why) => Toast::info(format!("not done: {why}")),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    async fn type_in(app: &mut App, text: &str) {
        for c in text.chars() {
            app.library_action(Action::InputChar(c)).await;
        }
        app.library_action(Action::ModalConfirm).await;
    }

    fn titles(app: &App) -> Vec<String> {
        app.ui
            .session_picker_state
            .shown(&app.ui.session_picker_entries)
            .iter()
            .map(|e| e.title.clone())
            .collect()
    }

    /// TUI-15, TUI-16: search narrows the library; label, rename and fork
    /// change the saved conversations; delete asks, then removes the marked
    /// ones.
    #[tokio::test]
    async fn the_library_searches_labels_renames_forks_and_deletes() {
        let (mut app, _rx) = App::for_testing();
        let marker = sven_session_store::new_session_id();
        let a = save(&format!("harbour {marker}"));
        save(&format!("release {marker}"));
        app.open_session_picker();

        app.library_action(Action::LibrarySearch).await;
        type_in(&mut app, &format!("harbour {marker}")).await;
        assert_eq!(titles(&app), [format!("harbour {marker}")]);

        app.library_action(Action::LibraryLabel).await;
        type_in(&mut app, "Pilot, ci").await;
        app.library_action(Action::LibraryRename).await;
        for _ in 0..80 {
            app.library_action(Action::InputBackspace).await;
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

        app.ui.session_picker_state.query = marker.clone();
        app.library_action(Action::LibraryFork).await;
        assert_eq!(titles(&app).len(), 3, "{:?}", titles(&app));

        for _ in 0..3 {
            app.library_action(Action::LibraryMark).await;
        }
        app.library_action(Action::LibraryDelete).await;
        type_in(&mut app, "n").await;
        assert_eq!(titles(&app).len(), 3, "anything but y deletes nothing");
        app.library_action(Action::LibraryDelete).await;
        type_in(&mut app, "y").await;
        assert!(titles(&app).is_empty(), "{:?}", titles(&app));
        assert!(!sven_session_store::session_path(&a).exists());
    }
}
