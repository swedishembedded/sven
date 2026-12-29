// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements tools that keep many agent conversations
// manageable for its clients. If your team needs expertise in agent session
// stores then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The session library (SL-SPEC-004 TUI-13 to TUI-16): every saved
//! conversation, searched, filtered by state and directory, marked, and
//! renamed, labelled, forked or deleted, one or many; Enter opens one. The
//! store is read and written off the drawing task (SL-SPEC-012 RSP-3): the
//! view asks for the list and the selected conversation's preview, and
//! draws what it has.

use std::collections::HashSet;

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};
use sven_session_store::{library::normalise_labels, UnifiedSessionEntry};

use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::session_picker::{Prompt, PromptKind, SessionPickerOverlay, SessionPickerState};
use crate::windows::view::{
    Effect, Entry, LibraryRequest, Load, Loaded, Next, Placeholder, Reply, Saved, Stand, Title,
    View, ViewContext,
};

/// The origin the library shows for a conversation of the server.
pub const SERVER_ORIGIN: &str = "server";

/// Whether a library entry is a conversation of the server.
pub(crate) fn is_server_entry(entry: &UnifiedSessionEntry) -> bool {
    entry.origin.as_deref() == Some(SERVER_ORIGIN) && entry.path.as_os_str().is_empty()
}

const HINTS: &[(Action, &str)] = &[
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
];

/// The library: the saved conversations as last read, and the person's
/// place, search, filters and marks among them.
#[derive(Default)]
pub(crate) struct LibraryView {
    /// The saved conversations and the server's that are not saved here,
    /// latest activity first.
    entries: Vec<UnifiedSessionEntry>,
    /// The saved conversations, as last read.
    local: Vec<UnifiedSessionEntry>,
    /// The account's conversations on the server, as last listed (TUI-26).
    server: Vec<UnifiedSessionEntry>,
    state: SessionPickerState,
    /// The preview of the selected conversation as read from its file; the
    /// lines of what waits in it are added from the model when drawn.
    preview: Vec<String>,
    /// The conversation the preview is of.
    previewed: Option<String>,
    /// The list came: until then the library says it loads.
    loaded: bool,
}

fn saved(entry: &UnifiedSessionEntry) -> Saved {
    Saved {
        id: entry.session_id.clone(),
        path: entry.path.clone(),
        legacy: entry.is_legacy,
        title: entry.title.clone(),
    }
}

impl LibraryView {
    pub(crate) fn boxed() -> Box<dyn View> {
        Box::new(Self::default())
    }

    /// A library that lists `entries` as they are (the snapshot tests and
    /// the demonstration screenshots).
    #[cfg(test)]
    pub(crate) fn listing(entries: Vec<UnifiedSessionEntry>) -> Box<dyn View> {
        Box::new(Self {
            local: entries.clone(),
            entries,
            loaded: true,
            ..Self::default()
        })
    }

    /// The list shown: the saved conversations and the server's not saved
    /// here, latest activity first.
    fn merge(&mut self) {
        let mut all = self.local.clone();
        all.extend(
            self.server
                .iter()
                .filter(|s| !self.local.iter().any(|l| l.session_id == s.session_id))
                .cloned(),
        );
        all.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        self.entries = all;
        let shown = self.shown();
        let at = self.state.list_state.selected().unwrap_or(0);
        self.state
            .list_state
            .select(Some(at.min(shown.saturating_sub(1))));
    }

    fn shown(&self) -> usize {
        self.state.shown(&self.entries).len()
    }

    fn selected(&self) -> Option<&UnifiedSessionEntry> {
        self.state.selected(&self.entries)
    }

    /// The entries an action applies to: the marked ones, or the selected
    /// one.
    fn targets(&self) -> Vec<Saved> {
        let ids = self.state.targets(&self.entries);
        self.entries
            .iter()
            .filter(|e| ids.contains(&e.session_id))
            .map(saved)
            .collect()
    }

    /// Asks for the preview of the selected conversation when it is not the
    /// one shown.
    fn preview_effects(&mut self) -> Vec<Effect> {
        let selected = self.selected().map(|e| (e.session_id.clone(), e.clone()));
        match selected {
            Some((id, entry)) if self.previewed.as_deref() != Some(&id) => {
                self.previewed = Some(id);
                self.preview = vec![entry.title.clone()];
                self.preview.extend(entry.working_directory.clone());
                if is_server_entry(&entry) {
                    self.preview
                        .push("On the server: Enter attaches this terminal to it".into());
                }
                // A conversation of the server has no file to preview.
                if entry.is_legacy || is_server_entry(&entry) {
                    Vec::new()
                } else {
                    vec![Effect::Load(Load::Preview {
                        entry: Entry(Box::new(entry)),
                    })]
                }
            }
            Some(_) => Vec::new(),
            None => {
                self.previewed = None;
                self.preview.clear();
                Vec::new()
            }
        }
    }

    /// A key while the person writes at the library's bottom line.
    fn prompt_action(&mut self, action: &Action) -> Reply {
        let state = &mut self.state;
        let Some(prompt) = state.prompt.as_mut() else {
            return Reply::took();
        };
        let mut effects = Vec::new();
        match action {
            Action::InputChar(c) => prompt.text.push(*c),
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
                    return Reply::took();
                };
                let text = prompt.text.trim().to_string();
                match prompt.kind {
                    PromptKind::Search => {}
                    PromptKind::Rename if !text.is_empty() => {
                        if let Some(entry) = self.state.selected(&self.entries) {
                            effects.push(Effect::Library(LibraryRequest::Rename {
                                entry: saved(entry),
                                title: text,
                            }));
                        }
                    }
                    PromptKind::Rename => {}
                    PromptKind::Label => effects.push(Effect::Library(LibraryRequest::Label {
                        bulk: !self.state.marked.is_empty(),
                        targets: self.targets(),
                        labels: normalise_labels(&text.split(',').collect::<Vec<_>>()),
                    })),
                    PromptKind::Delete if text.eq_ignore_ascii_case("y") => {
                        let targets = self.targets();
                        self.state.marked.clear();
                        effects.push(Effect::Library(LibraryRequest::Delete { targets }));
                    }
                    PromptKind::Delete => {}
                }
            }
            _ => return Reply::took(),
        }
        if let Some(Prompt {
            kind: PromptKind::Search,
            text,
        }) = &self.state.prompt
        {
            self.state.query = text.clone();
            self.state.list_state.select(Some(0));
        }
        effects.extend(self.preview_effects());
        Reply::Took(effects)
    }
}

impl View for LibraryView {
    fn name(&self) -> &'static str {
        "library"
    }

    fn title(&self, _cx: &ViewContext) -> Title {
        Title {
            name: "library".into(),
            state: crate::ui::session_picker::describe(&self.state, &self.entries),
            lit: false,
        }
    }

    fn min_size(&self) -> (u16, u16) {
        (40, 6)
    }

    fn scope(&self) -> Scope {
        if self.state.prompt.is_some() {
            Scope::PickerText
        } else {
            Scope::Picker
        }
    }

    fn hints(&self) -> &'static [(Action, &'static str)] {
        HINTS
    }

    fn placeholder(&self, _cx: &ViewContext) -> Option<Placeholder> {
        if !self.loaded {
            return Some(Placeholder {
                stand: Stand::Loading,
                what: "library: loading".into(),
                next: None,
            });
        }
        self.entries.is_empty().then(|| Placeholder {
            stand: Stand::Empty,
            what: "Your conversations show here.".into(),
            next: Some(Next::Do {
                words: "Start one in the chat".into(),
                action: Action::FocusInput,
                scope: Scope::Chat,
            }),
        })
    }

    fn opened(&mut self, _cx: &ViewContext) -> Vec<Effect> {
        vec![Effect::Load(Load::Library)]
    }

    fn loaded(&mut self, answer: Loaded) -> Vec<Effect> {
        match answer {
            Loaded::Library(entries) => {
                self.local = entries;
                self.merge();
                self.loaded = true;
                let shown = self.shown();
                let at = self.state.list_state.selected().unwrap_or(0);
                self.state
                    .list_state
                    .select(Some(at.min(shown.saturating_sub(1))));
                let entries = &self.entries;
                self.state
                    .marked
                    .retain(|id| entries.iter().any(|e| &e.session_id == id));
                self.previewed = None;
                self.preview_effects()
            }
            Loaded::Preview { id, lines } => {
                if self.previewed.as_deref() == Some(&id) {
                    self.preview.extend(lines);
                }
                Vec::new()
            }
            Loaded::Service(listed) => {
                // The server away leaves the saved conversations as they are.
                self.server = listed.unwrap_or_default();
                self.merge();
                self.preview_effects()
            }
            Loaded::Changes(_) => Vec::new(),
        }
    }

    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        _focused: bool,
    ) -> Option<Position> {
        // What waits in an open conversation comes from its model, so it is
        // current whatever the file says.
        self.state.needs_you = cx
            .conversations
            .iter()
            .filter(|c| !c.snapshot.attention.is_empty())
            .map(|c| c.id.as_str().to_string())
            .collect::<HashSet<_>>();
        let mut preview = self.preview.clone();
        if let Some(waiting) = self
            .previewed
            .as_ref()
            .and_then(|id| {
                cx.conversations
                    .iter()
                    .find(|c| c.id.as_str() == id.as_str())
            })
            .map(|c| &c.snapshot.attention)
            .filter(|w| !w.is_empty())
        {
            preview.push(String::new());
            preview.push(format!("{} waiting:", waiting.len()));
            preview.extend(
                waiting
                    .iter()
                    .map(|a| format!("  {}", sven_interaction::attention_detail(a).0)),
            );
        }
        self.state.preview = preview;
        SessionPickerOverlay {
            entries: &self.entries,
            state: &mut self.state,
            ascii: cx.ascii,
        }
        .render(area, buf);
        None
    }

    /// The conversation's id (MNU-6).
    fn menu(
        &self,
        _at: Option<Position>,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Vec<crate::windows::menu::MenuEntry> {
        use crate::windows::menu::MenuEntry;
        let Some(entry) = self.selected() else {
            return Vec::new();
        };
        vec![
            MenuEntry::copy("Copy the id", entry.session_id.clone(), "the id"),
            MenuEntry {
                words: "Export as ATIF".into(),
                does: crate::windows::menu::MenuDoes::Effects(vec![Effect::ExportConversation {
                    id: entry.session_id.clone(),
                    title: entry.title.clone(),
                }]),
            },
            MenuEntry::action("Open beside", Action::SessionPickerSelect),
            MenuEntry::action("Show here", Action::LibraryShowHere),
        ]
    }

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<crate::windows::selection::TextArea> {
        crate::ui::session_picker::rows_text(&self.state, &self.entries, area, cx.ascii)
            .into_iter()
            .collect()
    }

    #[cfg(test)]
    fn probe(&self) -> Vec<String> {
        self.state
            .shown(&self.entries)
            .iter()
            .map(|e| e.title.clone())
            .collect()
    }

    fn act(&mut self, action: &Action, _cx: &ViewContext) -> Reply {
        if self.state.prompt.is_some() {
            return self.prompt_action(action);
        }
        let shown = self.shown();
        let state = &mut self.state;
        match action {
            Action::SessionPickerNext => state.select_next(shown),
            Action::SessionPickerPrev => state.select_prev(shown),
            Action::SessionPickerClose | Action::ModalCancel => {
                return Reply::effect(Effect::Close)
            }
            Action::SessionPickerSelect | Action::LibraryShowHere => {
                let Some(entry) = self.selected() else {
                    return Reply::took();
                };
                let entry = Entry(Box::new(entry.clone()));
                return Reply::Took(vec![
                    Effect::Close,
                    if *action == Action::SessionPickerSelect {
                        Effect::OpenSaved(entry)
                    } else {
                        Effect::ShowSaved(entry)
                    },
                ]);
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
                if let Some(id) = state.selected(&self.entries).map(|e| e.session_id.clone()) {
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
                if let Some(e) = state.selected(&self.entries) {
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
                        .selected(&self.entries)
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
                if !state.targets(&self.entries).is_empty() {
                    state.prompt = Some(Prompt {
                        kind: PromptKind::Delete,
                        text: String::new(),
                    });
                }
            }
            Action::LibraryArchive => {
                let targets = self.targets();
                if targets.is_empty() {
                    return Reply::took();
                }
                // Archived ones leave the archive when every target is in
                // it; otherwise the targets go in (ARC-3).
                let archived = !targets.iter().all(|t| {
                    self.entries.iter().any(|e| {
                        e.session_id == t.id
                            && e.status == sven_session_store::ChatStatus::Archived
                    })
                });
                self.state.marked.clear();
                let mut effects = vec![Effect::Library(LibraryRequest::Archive {
                    targets,
                    archived,
                })];
                effects.extend(self.preview_effects());
                return Reply::Took(effects);
            }
            Action::LibraryFork => {
                if let Some(entry) = self.selected() {
                    let mut effects = vec![Effect::Library(LibraryRequest::Fork {
                        entry: saved(entry),
                    })];
                    effects.extend(self.preview_effects());
                    return Reply::Took(effects);
                }
            }
            _ => return Reply::took(),
        }
        Reply::Took(self.preview_effects())
    }
}
