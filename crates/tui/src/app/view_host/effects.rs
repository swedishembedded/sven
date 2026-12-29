// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works in any pane, for its clients. If your team needs expertise in
// extensible terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What a view asks of the application, and the application carrying it out.

use super::*;

impl App {
    /// Carries out what the view of pane `from` asked (VIEW-4); whether to
    /// quit.
    pub(crate) fn apply_effects(&mut self, from: PaneId, effects: Vec<Effect>) -> bool {
        for effect in effects {
            match effect {
                Effect::Close => self.close_pane(from),
                Effect::OpenView(name) => self.open_view(name),
                Effect::Write(text) => {
                    if let Some(text) = text {
                        self.input.cursor = text.len();
                        self.input.buffer = text;
                    }
                    // The source pane's input box (FOC-4): the chat's.
                    match self.chat_pane() {
                        Some(chat) => self.tab.set_focus(chat),
                        None => {
                            let area = self.ui.tab_area;
                            self.tab.open(
                                crate::views::chat::ChatView::boxed(),
                                Placement::Auto,
                                50,
                                area,
                            );
                        }
                    }
                    self.ui.focus = FocusPane::Input;
                }
                Effect::Toast(text) => self.ui.push_toast(crate::ui::toast::Toast::info(text)),
                Effect::Do(action) => {
                    if self.dispatch(action) {
                        return true;
                    }
                }
                Effect::Load(load) => self.start_load(from, load),
                Effect::Reviewed { root, path } => {
                    // The model and the view show it at once; the journal
                    // records it with the version seen, read off the
                    // drawing task.
                    let active = self.sessions.active_id.clone();
                    if let Some(model) = self.models.get_mut(&active) {
                        model.reviewed(&path);
                    }
                    self.background.spawn(move || Answer::Reviewed {
                        sha256: crate::app::changes::sha256_of(&root, &path),
                        path,
                    });
                }
                Effect::Edit { path, line } => self.pending_editor = Some((path, line)),
                // `Enter` in the library: beside; `e`: in the pane one came
                // from (OPEN-7).
                Effect::OpenSaved(entry) => {
                    let id = self.sessions.ensure_registered(*entry.0);
                    self.open_conversation_beside(id);
                }
                Effect::ShowSaved(entry) => {
                    let id = self.sessions.ensure_registered(*entry.0);
                    self.show_conversation_here(id);
                }
                Effect::Library(request) => self.change_library(request),
                Effect::SaveText { text } => self.open_file_dialog(
                    crate::app::file_dialog::DialogFor::Copy { text },
                    "Write to a file",
                    "copy.txt".into(),
                ),
                Effect::ExportConversation { id, title } => self.export_conversation(id, &title),
                Effect::Show { title, text } => {
                    let pager = crate::pager::PagerOverlay::with_title(
                        text.lines()
                            .map(|l| ratatui::text::Line::from(l.to_string()))
                            .collect(),
                        title,
                    );
                    self.open_with(crate::views::viewer::ViewerView::document(pager));
                }
                Effect::Copy { text, what } => self.copy_text(&text, what),
                Effect::Loop(request) => self.loop_request(request),
                Effect::ShowAgent(handle) => {
                    let session = self
                        .sessions
                        .find_by_buffer_handle(&handle)
                        .map(|e| e.id.clone());
                    match session {
                        Some(id) => {
                            if let Some(chat) = self.chat_pane() {
                                self.tab.set_focus(chat);
                            }
                            self.ui.focus = FocusPane::Chat;
                            self.switch_session(id);
                        }
                        None => self.ui.push_toast(crate::ui::toast::Toast::info(
                            "that agent's session is not open here",
                        )),
                    }
                }
                Effect::ShowConversation(id) => {
                    if id != self.sessions.active_id {
                        self.show_conversation_here(id);
                    }
                }
            }
        }
        self.follow_chat_focus();
        false
    }
}
