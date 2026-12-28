// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces that come back as the
// person left them, for its clients. If your team needs expertise in
// extensible terminal user interfaces then you can procure our services by
// sending an email to info@swedishembedded.com.
//! What start restores and what the terminal keeps (SL-SPEC-012 sections
//! 13.2 and 13.3): the arrangement at start, in the order of RST-9, and the
//! window state written whenever a person changed it, off the drawing task,
//! and once more on exit. Restore opens views and nothing else: it sends no
//! message, starts no turn and wakes nothing (RST-11, RST-14).

use crate::app::window_state::{PaneState, TabState, WindowState, WindowStore, VERSION};
use crate::app::App;
use crate::ui::toast::Toast;
use crate::windows::tab::Tab;

/// What the terminal starts from, read before it starts (RST-9).
pub struct WindowsStart {
    /// Where the window state is kept.
    pub store: WindowStore,
    /// The state as it was left, or the notice why it cannot be used.
    pub restored: Result<Option<WindowState>, String>,
    /// The layout the command line names (`--layout`).
    pub layout: Option<String>,
    /// The command line asked for a conversation (a prompt, `--resume`,
    /// a trajectory): the restored state's own is not brought back.
    pub conversation_asked: bool,
    /// How many conversations of the state are not here any more (RST-12).
    pub missing: usize,
}

impl App {
    /// The terminal's windows as they are: each tab's tree, the
    /// conversation of each chat pane and each pin, the shown tab and the
    /// pane in focus (RST-1). No content, draft or path.
    pub(crate) fn window_state(&self) -> WindowState {
        let active = self.conversation_key(&self.sessions.active_id);
        let of = |tab: &Tab| TabState {
            layout: tab.layout(),
            panes: tab
                .order()
                .into_iter()
                .map(|id| {
                    let pane = tab.pane(id);
                    // Each chat pane's own conversation, or the one in use
                    // (RST-13).
                    PaneState {
                        conversation: pane.filter(|p| p.view.name() == "chat").map(|p| {
                            p.view
                                .conversation()
                                .map_or_else(|| active.clone(), |c| self.conversation_key(c))
                        }),
                        pinned: pane.is_some_and(|p| p.pinned),
                    }
                })
                .collect(),
            focus: tab
                .order()
                .iter()
                .position(|id| *id == tab.focus())
                .unwrap_or(0),
        };
        let shown = self.tabs.shown();
        WindowState {
            version: VERSION,
            shown,
            tabs: (0..self.tabs.len())
                .filter_map(|i| {
                    if i == shown {
                        Some(of(&self.tab))
                    } else {
                        self.tabs.hidden(i).map(of)
                    }
                })
                .collect(),
        }
    }

    /// Arranges the terminal at start (RST-9): the layout the command line
    /// names, else the one `tui.windows.start` names, else the window
    /// state, else the chat alone.
    pub(crate) async fn start_windows(&mut self, start: WindowsStart) {
        let mut missing = start.missing;
        let named = start.layout.clone().or_else(|| {
            let configured = &self.tui_config.windows.start;
            (configured != "last").then(|| configured.clone())
        });
        match named {
            Some(name) => {
                if !self.apply_layout(&name).await {
                    self.ui
                        .push_toast(Toast::info(format!("there is no layout {name}")));
                }
            }
            None => match &start.restored {
                Ok(Some(state)) => missing += self.arrange_from(state).await,
                Ok(None) => {}
                Err(notice) => self.ui.push_toast(Toast::info(notice.clone())),
            },
        }
        // A conversation the command line asked for is the chat pane's in
        // focus; with no chat pane, one opens (RST-10).
        if start.conversation_asked {
            match self.chat_pane() {
                Some(id) => {
                    // It takes this pane; the one the pane held is not
                    // opened, and stays in the library (RST-10).
                    let asked = self.sessions.active_id.clone();
                    if let Some(pane) = self.tab.pane_mut(id) {
                        pane.view.keep_conversation(asked);
                    }
                    self.tab.set_focus(id);
                }
                None => self.open_view("chat").await,
            }
        }
        match missing {
            0 => {}
            1 => self.ui.push_toast(Toast::info(
                "1 conversation of the last layout is not here any more",
            )),
            n => self.ui.push_toast(Toast::info(format!(
                "{n} conversations of the last layout are not here any more"
            ))),
        }
        // The conversation of the chat pane in focus is the one in use.
        self.follow_chat_focus().await;
        self.window_store = Some(start.store);
        self.window_written = Some(self.window_state());
    }

    /// The id conversation `id` is saved and resumed by: the name of its
    /// session file (what `--resume` and `sven chats` take), which can
    /// differ from the id the terminal holds it by; its own id until it is
    /// saved.
    pub(crate) fn conversation_key(&self, id: &sven_session_store::SessionId) -> String {
        let path = if *id == self.sessions.active_id {
            self.session_path.clone()
        } else {
            self.sessions.get(id).and_then(|e| e.session_path.clone())
        };
        path.and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
            .unwrap_or_else(|| id.as_str().to_string())
    }

    /// Brings back the tabs of `state`, each arranged as it was, with its
    /// pins, its pane in focus and each chat pane's conversation (RST-13);
    /// returns how many of those conversations are not here any more. A
    /// state that names a view sven does not have is not used (RST-8).
    async fn arrange_from(&mut self, state: &WindowState) -> usize {
        for tab in &state.tabs {
            if let Err(message) =
                crate::windows::layout::check("of the last start", &tab.layout, &self.views)
            {
                self.ui
                    .push_toast(Toast::info(format!("{message}; starting with the chat")));
                return 0;
            }
        }
        let mut saved_sessions: Option<Vec<sven_session_store::UnifiedSessionEntry>> = None;
        // The account's conversations on the server, listed once when a pane
        // names one not saved here (RST-11, connected mode).
        let mut server: Option<Vec<crate::app::service_conversations::ServiceConversation>> = None;
        let mut missing = 0;
        for (index, saved) in state.tabs.iter().enumerate() {
            if index > 0 {
                let Some(view) = self.views.make("chat") else {
                    return missing;
                };
                let tab = self.tabs.make(view);
                self.show_made_tab(tab);
            }
            self.arrange_tab(&saved.layout).await;
            let order = self.tab.order();
            for (id, pane) in order.iter().zip(&saved.panes) {
                if pane.pinned {
                    self.tab.toggle_pin(*id);
                }
                let Some(conversation) = pane.conversation.as_deref() else {
                    continue;
                };
                if conversation == self.conversation_key(&self.sessions.active_id) {
                    continue;
                }
                let found = match self.restore_conversation(conversation, &mut saved_sessions) {
                    Some(id) => Some(id),
                    None => {
                        self.restore_server_conversation(conversation, &mut server)
                            .await
                    }
                };
                let kept = match found {
                    Some(id) => id,
                    None => {
                        missing += 1;
                        self.sessions.create_session("New chat")
                    }
                };
                if let Some(p) = self.tab.pane_mut(*id) {
                    p.view.keep_conversation(kept);
                }
            }
            if let Some(id) = order.get(saved.focus) {
                self.tab.set_focus(*id);
            }
        }
        self.show_tab(state.shown.min(self.tabs.len().saturating_sub(1)));
        missing
    }

    /// The conversation `id` of the window state, registered so its pane
    /// can show it, with its transcript read for that pane: by reading the
    /// session store and nothing more (RST-11). None when it is gone.
    fn restore_conversation(
        &mut self,
        id: &str,
        saved: &mut Option<Vec<sven_session_store::UnifiedSessionEntry>>,
    ) -> Option<sven_session_store::SessionId> {
        // An open conversation saved under that name, else a saved one.
        let open = self
            .sessions
            .entries
            .keys()
            .find(|k| self.conversation_key(k) == id)
            .cloned();
        let known = match open {
            Some(known) => known,
            None => {
                let list = saved.get_or_insert_with(|| {
                    sven_session_store::list_all_sessions(None).unwrap_or_default()
                });
                let stem = |p: &std::path::Path| p.file_stem().is_some_and(|s| s == id);
                let entry = list
                    .iter()
                    .find(|e| stem(&e.path) || e.session_id == id)?
                    .clone();
                self.sessions.ensure_registered(entry)
            }
        };
        if let Some((chat, _)) = self.load_chat_and_history_from_disk(&known) {
            self.chat_previews.insert(known.clone(), chat);
        }
        Some(known)
    }

    /// Conversation `id` of the window state when the server still gives it
    /// to the account (RST-11): found by reading the conversation list once,
    /// and registered as the library opens one, to be attached to when its
    /// pane is in use. Nothing is started, attached or woken to find it.
    async fn restore_server_conversation(
        &mut self,
        id: &str,
        listed: &mut Option<Vec<crate::app::service_conversations::ServiceConversation>>,
    ) -> Option<sven_session_store::SessionId> {
        let server = self.service_conversations.clone()?;
        if listed.is_none() {
            // The server away: nothing of it is restored, as for a gone conversation.
            *listed = Some(server.list().await.unwrap_or_default());
        }
        let found = listed.as_ref()?.iter().find(|c| c.id == id)?.clone();
        Some(
            self.sessions
                .ensure_registered(crate::app::service_conversations::library_entry(found)),
        )
    }

    /// Sends the window state to the writer when a person changed it since
    /// it was last written (RST-1). The file is written off the drawing
    /// task (RSP-1).
    pub(crate) fn save_windows(&mut self) {
        if self.window_store.is_none() {
            return;
        }
        let now = self.window_state();
        if self.window_written.as_ref() == Some(&now) {
            return;
        }
        if let Some((writer, _)) = &self.window_writer {
            let _ = writer.send(Some(now.clone()));
        }
        self.window_written = Some(now);
    }

    /// Starts the task that writes each new window state, in order, the
    /// newest one when several wait; one notice if a write fails (RST-5).
    pub(crate) fn start_window_writer(&mut self) {
        let Some(store) = self.window_store.clone() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::watch::channel::<Option<WindowState>>(None);
        let toasts = self.toast_tx.clone();
        let task = tokio::spawn(async move {
            let mut said = false;
            while rx.changed().await.is_ok() {
                let Some(state) = rx.borrow_and_update().clone() else {
                    continue;
                };
                let store = store.clone();
                let written = tokio::task::spawn_blocking(move || store.write(&state)).await;
                if let Ok(Err(e)) = written {
                    tracing::warn!("the window state could not be written: {e}");
                    if !said {
                        said = true;
                        if let Some(t) = &toasts {
                            let _ = t
                                .send(Toast::info(
                                    "the layout cannot be kept for the next start here",
                                ))
                                .await;
                        }
                    }
                }
            }
        });
        self.window_writer = Some((tx, task));
    }

    /// Writes the window state on exit, after the last frame (RST-1), once
    /// the writer has finished what it was writing, so an older state never
    /// lands after it.
    pub(crate) async fn save_windows_on_exit(&mut self) {
        if let Some((tx, task)) = self.window_writer.take() {
            drop(tx);
            let _ = task.await;
        }
        if let Some(store) = &self.window_store {
            if let Err(e) = store.write(&self.window_state()) {
                tracing::warn!("the window state could not be written: {e}");
            }
        }
    }
}
