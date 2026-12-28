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
        let conversation = self.sessions.active_id.as_str().to_string();
        let of = |tab: &Tab| TabState {
            layout: tab.layout(),
            panes: tab
                .order()
                .into_iter()
                .map(|id| {
                    let pane = tab.pane(id);
                    PaneState {
                        conversation: pane
                            .is_some_and(|p| p.view.name() == "chat")
                            .then(|| conversation.clone()),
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
                Ok(Some(state)) => self.arrange_from(state).await,
                Ok(None) => {}
                Err(notice) => self.ui.push_toast(Toast::info(notice.clone())),
            },
        }
        // A conversation the command line asked for is the chat pane's in
        // focus; with no chat pane, one opens (RST-10).
        if start.conversation_asked {
            match self.chat_pane() {
                Some(id) => self.tab.set_focus(id),
                None => self.open_view("chat").await,
            }
        }
        match start.missing {
            0 => {}
            1 => self.ui.push_toast(Toast::info(
                "1 conversation of the last layout is not here any more",
            )),
            n => self.ui.push_toast(Toast::info(format!(
                "{n} conversations of the last layout are not here any more"
            ))),
        }
        self.window_store = Some(start.store);
        self.window_written = Some(self.window_state());
    }

    /// Brings back the tabs of `state`, each arranged as it was, with its
    /// pins and its pane in focus. A state that names a view sven does not
    /// have is not used (RST-8).
    async fn arrange_from(&mut self, state: &WindowState) {
        for tab in &state.tabs {
            if let Err(message) =
                crate::windows::layout::check("of the last start", &tab.layout, &self.views)
            {
                self.ui
                    .push_toast(Toast::info(format!("{message}; starting with the chat")));
                return;
            }
        }
        for (index, saved) in state.tabs.iter().enumerate() {
            if index > 0 {
                let Some(view) = self.views.make("chat") else {
                    return;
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
            }
            if let Some(id) = order.get(saved.focus) {
                self.tab.set_focus(*id);
            }
        }
        self.show_tab(state.shown.min(self.tabs.len().saturating_sub(1)));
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
