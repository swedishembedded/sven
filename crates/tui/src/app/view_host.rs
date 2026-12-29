// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The application's side of the view contract (SL-SPEC-012 ARC-2, ARC-3):
//! it opens views by their registered names, lends them a read-only context,
//! routes keys to the view that shows, and carries out the effects a view
//! returns. Until panes come (W2) a view shows over the whole frame, as the
//! full-screen views did; the palette stays a float over it.

use ratatui::{buffer::Buffer, layout::Rect};
use sven_frontend::agent::AgentRequest;
use tokio::sync::mpsc;

use super::App;
use crate::keys::Action;
use crate::ui::FocusPane;
use crate::windows::registry::Place;
use crate::windows::tab::Placement;
use crate::windows::view::{
    Conversation, Effect, LibraryRequest, Load, Loaded, Reply, View, ViewContext,
};
use crate::windows::{Dir, PaneId, Side};

/// What comes back from work done off the drawing task (SL-SPEC-012 RSP-3).
#[derive(Debug)]
pub(crate) enum Answer {
    /// The answer to a view's load: the pane that asked, the kind and the
    /// generation of its request.
    Loaded {
        pane: PaneId,
        kind: &'static str,
        generation: u64,
        answer: Loaded,
    },
    /// What a request of the library did to the store, or why not.
    Library(Result<String, String>),
    /// The listing of a folder the file dialog asked for (FDL-4).
    Folder {
        generation: u64,
        dir: std::path::PathBuf,
        listing: crate::windows::files::Listing,
    },
    /// What a write the person asked for did (FDL-5, CPY-3).
    Written(Result<String, String>),
    /// The digest of the version of a file the person reviewed.
    Reviewed {
        path: String,
        sha256: Option<String>,
    },
    /// The service's choices for the picker's text (ATT-3).
    ServiceChoices {
        generation: u64,
        answer: Result<crate::app::attach_service::ServiceChoices, String>,
    },
    /// The statuses of the MCP servers, for the inspector.
    McpStatuses(Vec<sven_mcp_client::ServerStatusSummary>),
    /// The text of Neovim's buffer, read for `why`.
    NvimBuffer {
        why: crate::app::nvim_worker::BufferRead,
        content: Result<String, String>,
    },
    /// The items of a message read for it, each as the file it was kept in
    /// with its size, in the order of the message's pills; or why one could
    /// not be read (ATT-5).
    Read {
        generation: u64,
        answer: Result<Vec<(std::path::PathBuf, usize)>, String>,
    },
}

/// The channel the workers answer on, and what the drawing task expects.
/// Unbounded: each answer is the outcome of one request a person made, so
/// their number is bounded by what the person did (RSP-9).
pub(crate) struct Background {
    tx: mpsc::UnboundedSender<Answer>,
    /// Taken by the event loop of `run`, which waits on it beside the
    /// terminal and the agents; a test takes the answers from it directly.
    pub(crate) rx: Option<mpsc::UnboundedReceiver<Answer>>,
    /// The generation of the newest load of each kind for each pane; an
    /// older answer is dropped.
    newest: std::collections::HashMap<(PaneId, &'static str), u64>,
    /// The generation of the last request sent, of any kind.
    sent: u64,
    /// Requests sent and not yet answered.
    pub(crate) outstanding: usize,
    /// What carries out a load on a worker: the store, the files and `git`,
    /// or a test's stand-in.
    loader: Loader,
}

/// Carries out a load, on a worker.
pub(crate) type Loader = std::sync::Arc<dyn Fn(Load) -> Loaded + Send + Sync>;

/// The loads as the terminal carries them out: the store, the files, `git`.
fn real_load(load: Load) -> Loaded {
    match load {
        Load::Changes { root, files } => Loaded::Changes(crate::app::changes::load(files, &root)),
        Load::Library => Loaded::Library(crate::app::library::list()),
        Load::Preview { entry } => Loaded::Preview {
            lines: crate::app::library::preview_of(&entry.0),
            id: entry.0.session_id.clone(),
        },
    }
}

impl Background {
    pub(crate) fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            tx,
            rx: Some(rx),
            newest: std::collections::HashMap::new(),
            sent: 0,
            outstanding: 0,
            loader: std::sync::Arc::new(real_load),
        }
    }

    /// Carries out every load with `loader` instead (the tests' stand-ins).
    #[cfg(test)]
    pub(crate) fn load_with(&mut self, loader: Loader) {
        self.loader = loader;
    }

    /// A copy of the sender the workers answer with.
    pub(crate) fn answers_tx(&self) -> mpsc::UnboundedSender<Answer> {
        self.tx.clone()
    }

    /// Notes that a worker that is not started by [`Self::spawn`] will
    /// answer once.
    pub(crate) fn expect_answer(&mut self) {
        self.outstanding += 1;
    }

    /// Runs `work`, a request to a service, on the runtime and sends its
    /// answer back, as [`Self::spawn`] does for blocking work.
    pub(crate) fn spawn_async(
        &mut self,
        work: impl std::future::Future<Output = Answer> + Send + 'static,
    ) {
        self.outstanding += 1;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(work.await);
        });
    }

    /// Runs `work` on a blocking worker and sends its answer back.
    pub(crate) fn spawn(&mut self, work: impl FnOnce() -> Answer + Send + 'static) {
        self.outstanding += 1;
        let tx = self.tx.clone();
        tokio::task::spawn_blocking(move || {
            // The receiver lives as long as the app; a send after it is
            // gone has no one to tell.
            let _ = tx.send(work());
        });
    }
}

impl App {
    /// The pane in focus.
    pub(crate) fn focused_pane(&self) -> PaneId {
        self.tab.focus()
    }

    /// The pane of the chat, when the tab has one.
    pub(crate) fn chat_pane(&self) -> Option<PaneId> {
        self.tab.find("chat")
    }

    /// Whether the chat's pane has focus: keys and the cursor are the
    /// chat's.
    pub(crate) fn chat_has_focus(&self) -> bool {
        self.chat_pane() == Some(self.focused_pane())
    }

    /// The name of the view in the pane in focus.
    pub(crate) fn focused_view_name(&self) -> &'static str {
        self.tab
            .pane(self.focused_pane())
            .map_or("", |p| p.view.name())
    }

    /// A view-opening key (OPEN-1): the view in focus closes; a view the tab
    /// shows gets focus; any other opens in a new pane beside the pane in
    /// focus, where the registry places it (OPEN-2 to OPEN-4), or in a tab
    /// of its own with `tui.windows.open: tab` (OPEN-5).
    pub(crate) fn open_view(&mut self, name: &str) {
        if self.focused_view_name() == name {
            self.close_pane(self.focused_pane());
            return;
        }
        if let Some(id) = self.tab.find(name) {
            self.tab.set_focus(id);
            return;
        }
        let Some(spec) = self.views.get(name) else {
            return;
        };
        let placement = match spec.place {
            Place::Auto => Placement::Auto,
            Place::FarBelow => Placement::Far(Side::Bottom),
        };
        let share = spec.share;
        let Some(view) = self.views.make(name) else {
            return;
        };
        let id = self.place(view, placement, share);
        self.view_opened(id);
    }

    /// Puts a new view where `tui.windows.open` says: in a pane of the tab
    /// at `placement`, or in a tab of its own (OPEN-5).
    pub(crate) fn place(
        &mut self,
        view: Box<dyn View>,
        placement: Placement,
        share: u16,
    ) -> PaneId {
        match self.tui_config.windows.open {
            sven_frontend::WindowOpen::Beside => {
                let area = self.ui.tab_area;
                self.tab.open(view, placement, share, area)
            }
            sven_frontend::WindowOpen::Tab => {
                let tab = self.tabs.make(view);
                self.show_made_tab(tab);
                self.focused_pane()
            }
        }
    }

    /// Opens `view`, made by the application rather than by its name (a
    /// document in the viewer, an inspector page), as a view-opening key
    /// opens one: beside the pane in focus, where the registry places its
    /// name (OPEN-2). A pane in focus that holds a view of that name shows
    /// the new one instead (the viewer shows the newest document).
    pub(crate) fn open_with(&mut self, view: Box<dyn View>) -> PaneId {
        let name = view.name();
        if self.focused_view_name() == name {
            let id = self.focused_pane();
            self.tab.put(id, view);
            return id;
        }
        let (placement, share) = match self.views.get(name) {
            Some(spec) if spec.place == Place::FarBelow => {
                (Placement::Far(Side::Bottom), spec.share)
            }
            Some(spec) => (Placement::Auto, spec.share),
            None => (Placement::Auto, 50),
        };
        self.place(view, placement, share)
    }

    /// The view of pane `name`, when the tab shows one (the tests).
    #[cfg(test)]
    pub(crate) fn view_named(&self, name: &str) -> Option<&dyn View> {
        self.tab
            .find(name)
            .and_then(|id| self.tab.pane(id))
            .map(|p| p.view.as_ref())
    }

    /// Asks the new view of pane `id` what it loads, and carries it out.
    fn view_opened(&mut self, id: PaneId) {
        let effects = self.with_pane(id, |v, cx| v.opened(cx)).unwrap_or_default();
        self.apply_effects(id, effects);
    }

    /// Splits the pane in focus with a second view of its kind (WIN-6).
    pub(crate) fn split_pane(&mut self, dir: Dir) {
        let name = self.focused_view_name();
        let Some(view) = self.views.make(name) else {
            return;
        };
        let id = self.tab.split(view, dir);
        self.view_opened(id);
    }

    /// Closes pane `id` (WIN-7). A chat pane that closes stops nothing: its
    /// conversation goes on and is in the library. The last pane of a tab
    /// closes the tab; the last pane of the last tab is not closed: the
    /// toast says how to quit.
    pub(crate) fn close_pane(&mut self, id: PaneId) {
        if self.tab.close(id).is_err() && !self.close_shown_tab() {
            self.ui.push_toast(crate::ui::toast::Toast::info(
                "the last pane stays; /quit to leave sven",
            ));
        }
    }

    /// Starts `load` off the drawing task for pane `pane`, as the newest of
    /// its kind there.
    fn start_load(&mut self, pane: PaneId, load: Load) {
        let kind = match &load {
            Load::Changes { .. } => "changes",
            Load::Library => "library",
            Load::Preview { .. } => "preview",
        };
        // With the saved conversations, the account's on the server (TUI-26).
        if matches!(load, Load::Library) {
            if let Some(server) = self.service_conversations.clone() {
                self.background.sent += 1;
                let generation = self.background.sent;
                self.background.newest.insert((pane, "service"), generation);
                self.background.spawn_async(async move {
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
        self.background.sent += 1;
        let generation = self.background.sent;
        self.background.newest.insert((pane, kind), generation);
        let loader = self.background.loader.clone();
        self.background.spawn(move || Answer::Loaded {
            pane,
            kind,
            generation,
            answer: loader(load),
        });
    }

    /// Changes saved conversations: an open one is renamed and labelled in
    /// the terminal at once, so its next save keeps the change; the files
    /// are written off the drawing task.
    fn change_library(&mut self, request: LibraryRequest) {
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
        let Some(server) = self.service_conversations.clone().filter(|_| !ids.is_empty()) else {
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

    /// A key map action for the view in focus, as a key in it raises (the
    /// palette and the slash commands reach a view this way). Whether to
    /// quit.
    pub(crate) fn view_action(&mut self, action: Action) -> bool {
        let id = self.focused_pane();
        match self.with_pane(id, |v, cx| v.act(&action, cx)) {
            Some(Reply::Took(effects)) => self.apply_effects(id, effects),
            _ => false,
        }
    }

    /// Takes one answer of the work done off the drawing task.
    pub(crate) fn receive_background(&mut self, answer: Answer) -> bool {
        self.background.outstanding = self.background.outstanding.saturating_sub(1);
        match answer {
            Answer::Loaded {
                pane,
                kind,
                generation,
                answer,
            } => {
                // Only the newest request's answer of its kind is shown, and
                // only to a pane still open (RSP-3).
                if self.background.newest.get(&(pane, kind)) != Some(&generation) {
                    return false;
                }
                let Some(mut view) = self.tab.take(pane) else {
                    return false;
                };
                let effects = view.loaded(answer);
                self.tab.put(pane, view);
                self.apply_effects(pane, effects);
            }
            Answer::Folder {
                generation,
                dir,
                listing,
            } => self.folder_listed(generation, &dir, listing),
            Answer::Written(said) => self.written(said),
            Answer::ServiceChoices { generation, answer } => {
                self.picker_service_listed(generation, answer)
            }
            Answer::Read { generation, answer } => self.references_read(generation, answer),
            Answer::McpStatuses(statuses) => self.open_mcp_inspector(&statuses),
            Answer::NvimBuffer { why, content } => return self.nvim_buffer_read(why, content),
            Answer::Library(outcome) => {
                self.ui
                    .push_toast(crate::ui::toast::Toast::info(match outcome {
                        Ok(done) => done,
                        Err(why) => format!("not done: {why}"),
                    }));
                if let Some(pane) = self.tab.find("library") {
                    self.start_load(pane, Load::Library);
                }
            }
            Answer::Reviewed { path, sha256 } => {
                let Some(tx) = self.agent.tx.clone() else {
                    return false;
                };
                if self
                    .agent
                    .outbox
                    .send(&tx, AgentRequest::MarkReviewed { path, sha256 })
                    .is_err()
                {
                    self.agent.notice = Some("warning: the agent session has stopped".into());
                }
            }
        }
        false
    }

    /// Lends `view` a context built from the application, for one call.
    pub(crate) fn with_view<R>(
        &self,
        view: &mut dyn View,
        work: impl FnOnce(&mut dyn View, &ViewContext) -> R,
    ) -> R {
        self.with_context(|cx| work(view, cx))
    }

    /// Lends a context built from the application, for one call, with no
    /// Neovim screen.
    pub(crate) fn with_context<R>(&self, work: impl FnOnce(&ViewContext) -> R) -> R {
        let no_lines = Vec::new();
        self.with_context_drawing(
            crate::app::chat_draw::NvimFrame {
                lines: &no_lines,
                scroll: 0,
                cursor: None,
            },
            work,
        )
    }

    /// Lends `view` a context with the embedded Neovim's screen of this
    /// frame, for the chat to draw.
    pub(crate) fn with_view_drawing<R>(
        &self,
        view: &mut dyn View,
        nvim: crate::app::chat_draw::NvimFrame<'_>,
        work: impl FnOnce(&mut dyn View, &ViewContext) -> R,
    ) -> R {
        self.with_context_drawing(nvim, |cx| work(view, cx))
    }

    /// Lends a context with the embedded Neovim's screen of this frame.
    fn with_context_drawing<R>(
        &self,
        nvim: crate::app::chat_draw::NvimFrame<'_>,
        work: impl FnOnce(&ViewContext) -> R,
    ) -> R {
        let titled: Vec<(_, String)> = self
            .sessions
            .display_order
            .iter()
            .filter_map(|id| {
                let snapshot = self.models.get(id)?.snapshot();
                let title = self
                    .sessions
                    .get(id)
                    .map_or_else(|| id.as_str().to_string(), |e| e.title.clone());
                Some(((id, snapshot), title))
            })
            .collect();
        let conversations: Vec<Conversation> = titled
            .iter()
            .map(|((id, snapshot), title)| Conversation {
                id,
                title,
                snapshot,
            })
            .collect();
        let column = crate::app::chat_draw::ChatColumn { app: self, nvim };
        let cx = ViewContext {
            keymap: &self.keymap,
            ascii: self.ascii(),
            now: std::time::Instant::now(),
            subject: Some(&self.sessions.active_id),
            snapshot: self.active_snapshot(),
            conversations: &conversations,
            anim_frame: self.agent.anim_frame,
            workdir: &self.workdir,
            transcript: &self.chat.lines,
            chat: Some(&column),
        };
        work(&cx)
    }

    /// Lends the view of pane `id` a context, for one call; `None` when the
    /// tab has no such pane.
    pub(crate) fn with_pane<R>(
        &mut self,
        id: PaneId,
        work: impl FnOnce(&mut dyn View, &ViewContext) -> R,
    ) -> Option<R> {
        let mut view = self.tab.take(id)?;
        let out = self.with_view(view.as_mut(), work);
        self.tab.put(id, view);
        Some(out)
    }

    /// Draws every pane of the tab into `area` with its chrome (CHR-1 to
    /// CHR-7), and returns the cursor of the pane in focus.
    pub(crate) fn draw_panes(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        nvim: &crate::app::chat_draw::NvimFrame<'_>,
    ) -> Option<ratatui::layout::Position> {
        use crate::windows::Folded;
        self.ui.tab_area = area;
        let arranged = self.tab.arrange(area);
        let many = self.tab.len() > 1;
        let focus = self.focused_pane();
        let ascii = self.ascii();
        let mut cursor = None;
        // Decided before the loop takes each view out of the tab to draw it.
        let in_use = self.chat_in_use();
        for (id, rect, folded) in arranged.panes {
            if rect.height == 0 || rect.width == 0 {
                continue;
            }
            let Some(mut view) = self.tab.take(id) else {
                continue;
            };
            let focused = id == focus;
            let content = Rect {
                y: rect.y + 1,
                height: rect.height - 1,
                ..rect
            };
            let frame_nvim = crate::app::chat_draw::NvimFrame {
                lines: nvim.lines,
                scroll: nvim.scroll,
                cursor: nvim.cursor,
            };
            let keymap = &self.keymap;
            // A chat pane that keeps a conversation not in use draws it
            // from its session entry (ARC-6).
            let other = view
                .conversation()
                .filter(|c| **c != self.sessions.active_id)
                .cloned();
            // A second chat pane of the conversation in use draws it where
            // it was left (WIN-6).
            let copy = other.is_none() && view.name() == "chat" && in_use != Some(id);
            let (title, drawn) = if copy {
                if folded == Folded::Open && content.height > 0 {
                    ratatui::widgets::Widget::render(ratatui::widgets::Clear, content, buf);
                    self.draw_chat_copy(id, content, buf);
                }
                (
                    self.other_chat_title(&self.sessions.active_id.clone()),
                    None,
                )
            } else if let Some(other) = other {
                if folded == Folded::Open && content.height > 0 {
                    ratatui::widgets::Widget::render(ratatui::widgets::Clear, content, buf);
                    self.draw_other_chat(&other, content, buf);
                }
                (self.other_chat_title(&other), None)
            } else {
                self.with_view_drawing(view.as_mut(), frame_nvim, |v, cx| {
                    let mut title = v.title(cx);
                    let open = folded == Folded::Open && content.height > 0;
                    // A view with nothing to show says so through one widget
                    // (PH-1), and its title names its state (PH-4).
                    let drawn = match v.placeholder(cx) {
                        Some(placeholder) => {
                            if title.state.is_empty() {
                                title.state = placeholder.stand.word().into();
                            }
                            if open {
                                ratatui::widgets::Widget::render(
                                    ratatui::widgets::Clear,
                                    content,
                                    buf,
                                );
                                crate::windows::chrome::placeholder(
                                    buf,
                                    content,
                                    &placeholder,
                                    keymap,
                                );
                            }
                            None
                        }
                        None => open.then(|| v.draw(content, buf, cx, focused)).flatten(),
                    };
                    (title, drawn)
                })
            };
            self.tab.put(id, view);
            // A pinned pane says so (SEL-4); a zoomed one too (WIN-8).
            let mut title = title;
            if focused && self.tab.zoomed() {
                title.name.push_str(" [Z]");
            }
            if self.tab.pane(id).is_some_and(|p| p.pinned) {
                title.state = if title.state.is_empty() {
                    "pinned".into()
                } else {
                    format!("{} · pinned", title.state)
                };
            }
            // The selection of this pane, over what the view drew (SLC-5).
            if let Some(selection) = self.ui.selection.filter(|s| s.pane == id) {
                let areas = self.pane_text_areas(id, content);
                match areas.get(selection.area) {
                    Some(text_area) if selection.holds(text_area) => {
                        let (start, end) = selection.span(text_area);
                        crate::windows::selection::highlight(buf, text_area, start, end);
                    }
                    // Its words are gone: so is it (SLC-4).
                    _ => self.ui.selection = None,
                }
            }
            crate::windows::chrome::title_row(
                buf,
                Rect { height: 1, ..rect },
                &title,
                crate::windows::chrome::Emphasis::of(focused, many, self.ui.resizing && focused),
                ascii,
            );
            if focused {
                cursor = drawn;
            }
        }
        for separator in arranged.separators {
            crate::windows::chrome::separator(buf, separator, ascii);
        }
        cursor
    }

    /// A key in the pane in focus that is not the chat's: the key map in the
    /// view's scopes (KEYW-3), then the view, then the application for an
    /// action the view does not take (ARC-3). Whether to quit.
    pub(crate) fn pane_key(&mut self, k: &crossterm::event::KeyEvent) -> bool {
        let id = self.focused_pane();
        let scopes = if self.ui.resizing {
            vec![crate::keymap::Scope::Resize]
        } else {
            let mut scopes = self.with_pane(id, |v, cx| v.scopes(cx)).unwrap_or_default();
            // A selection made by keys takes its keys first (VIS-1).
            if self.ui.selection.is_some_and(|s| s.pane == id && s.by_keys) {
                scopes.insert(0, crate::keymap::Scope::Select);
            }
            scopes
        };
        let Some(action) = self.keymap.press_in(
            &scopes,
            &mut self.ui.pending_keys,
            crate::keymap::Chord::of(k),
        ) else {
            return false;
        };
        if self.window_command(&action) {
            return false;
        }
        if self.select_key(id, &action) {
            return false;
        }
        match self.with_pane(id, |v, cx| v.act(&action, cx)) {
            Some(Reply::Took(effects)) => self.apply_effects(id, effects),
            _ => self.dispatch(action),
        }
    }

    /// A mouse event over the panes: a press puts focus on the pane under
    /// the pointer (MOU-1); the wheel scrolls the pane under the pointer and
    /// moves no focus (MOU-4). A pane that is not the chat gets the event;
    /// `None` leaves an event over the chat to the chat's own handling.
    pub(crate) fn pane_mouse(&mut self, mouse: &crossterm::event::MouseEvent) -> Option<bool> {
        use crossterm::event::{MouseButton, MouseEventKind};
        let area = self.ui.tab_area;
        // A border taken by a press follows the pointer until the release
        // (MOU-2, MOU-3); a press on a border or a title rule takes it.
        let taken = match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => self.border_drag_to(mouse.column, mouse.row),
            MouseEventKind::Up(MouseButton::Left) => self.border_release(),
            MouseEventKind::Down(MouseButton::Left) => self.border_press(mouse.column, mouse.row),
            _ => false,
        };
        if taken {
            return Some(false);
        }
        // A drag that began in a pane keeps selecting there wherever the
        // pointer goes (SLC-1), and its release copies (SLC-3).
        if let Some(selection) = self.ui.selection.filter(|s| s.dragging) {
            match mouse.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    self.extend_selection(selection, mouse.column, mouse.row);
                    return Some(false);
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    // A press and a release at one place in the chat is a
                    // click: the chat takes it on (SLC-3).
                    let click = selection.is_empty()
                        && Some(selection.pane) == self.chat_pane()
                        && mouse.modifiers.is_empty();
                    let quit = self.finish_selection();
                    return if click { None } else { Some(quit) };
                }
                _ => {}
            }
        }
        let (id, rect) = self
            .tab
            .arrange(area)
            .panes
            .into_iter()
            .find(|(_, r, _)| r.contains(ratatui::layout::Position::new(mouse.column, mouse.row)))
            .map(|(id, r, _)| (id, r))?;
        let wheel = matches!(
            mouse.kind,
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown
        );
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.tab.set_focus(id);
            self.ui.selection = None;
        }
        // The wheel over a second chat pane of the conversation in use
        // scrolls that pane alone (WIN-6).
        let copy = self.tab.pane(id).is_some_and(|p| {
            p.view.name() == "chat"
                && p.view
                    .conversation()
                    .is_none_or(|c| *c == self.sessions.active_id)
        });
        if wheel && copy && self.chat_in_use() != Some(id) {
            self.scroll_chat_copy(
                id,
                if mouse.kind == MouseEventKind::ScrollUp {
                    -3
                } else {
                    3
                },
            );
            return Some(false);
        }
        let content = Rect {
            y: rect.y + 1,
            height: rect.height.saturating_sub(1),
            ..rect
        };
        if Some(id) == self.chat_pane() {
            // The chat's own clicks follow a press that began a selection;
            // a double or triple click only selects (SLC-3). A press with a
            // modifier is the terminal's, to open a link (MOU-5).
            if mouse.modifiers.is_empty() {
                self.undo_click_toggle(id, mouse);
                let press = self.begin_selection(id, content, mouse);
                if press.is_some_and(|p| p.count > 1) {
                    return Some(false);
                }
            }
            return None;
        }
        if !wheel && id != self.focused_pane() {
            return Some(false);
        }
        self.begin_selection(id, content, mouse);
        match self.with_pane(id, |v, cx| v.mouse(mouse, content, cx)) {
            Some(Reply::Took(effects)) => Some(self.apply_effects(id, effects)),
            _ => Some(false),
        }
    }

    /// A press of the left button in a text area of pane `id` begins a
    /// selection there (SLC-1); a double click selects the word, a triple
    /// click the line, each copied on release (SLC-3). The press, when it
    /// was in a text area.
    fn begin_selection(
        &mut self,
        id: PaneId,
        content: Rect,
        mouse: &crossterm::event::MouseEvent,
    ) -> Option<crate::windows::selection::Press> {
        use crate::windows::selection::{whole_line, word, Press, Selection};
        use crossterm::event::{MouseButton, MouseEventKind};
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return None;
        }
        let areas = self.pane_text_areas(id, content);
        let (index, text) = areas
            .iter()
            .enumerate()
            .find(|(_, a)| a.contains(mouse.column, mouse.row))?;
        let at = text.at(mouse.column, mouse.row);
        let press = Press::after(
            self.ui.last_press,
            tokio::time::Instant::now(),
            id,
            index,
            at,
        );
        self.ui.last_press = Some(press);
        let (anchor, end) = match press.count {
            2 => word(&text.lines, at),
            3 => whole_line(&text.lines, at),
            _ => (at, at),
        };
        self.ui.selection = Some(Selection {
            pane: id,
            area: index,
            anchor,
            end,
            dragging: true,
            words: None,
            by_keys: false,
            inclusive: false,
            lines: false,
        });
        Some(press)
    }

    /// A press soon after a click that expanded or collapsed a chat entry
    /// is the second of a double click: the entry goes back, so the text
    /// stays where the first press found it (SLC-3).
    fn undo_click_toggle(&mut self, id: PaneId, mouse: &crossterm::event::MouseEvent) {
        use crossterm::event::{MouseButton, MouseEventKind};
        let Some(item) = self.ui.last_click_toggle.take() else {
            return;
        };
        let soon = self.ui.last_press.is_some_and(|p| {
            p.pane == id
                && tokio::time::Instant::now().saturating_duration_since(p.when)
                    <= crate::windows::selection::MULTI_CLICK
        });
        if soon && matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            self.chat.focus = Some(item);
            self.toggle_chat_item();
        }
    }

    /// The text areas of pane `id` drawn into `content`. A chat pane that
    /// is not the one holding the conversation's cursor has none: it shows
    /// the end of the transcript or another conversation (WIN-6).
    pub(crate) fn pane_text_areas(
        &mut self,
        id: PaneId,
        content: Rect,
    ) -> Vec<crate::windows::selection::TextArea> {
        if self.is_chat(id) && self.chat_in_use() != Some(id) {
            return Vec::new();
        }
        self.with_pane(id, |v, cx| v.text_areas(content, cx))
            .unwrap_or_default()
    }

    /// Scrolls text area `index` of pane `id` by `lines`, down when
    /// positive (SLC-2, VIS-2). The chat's scroll is the application's.
    pub(crate) fn scroll_text_in(&mut self, id: PaneId, index: usize, lines: i32) {
        if self.is_chat(id) {
            if self.chat_in_use() == Some(id) {
                self.scroll_chat_text(index, lines);
            }
        } else {
            self.with_pane(id, |v, _| v.scroll_text(index, lines));
        }
    }

    /// The pane drawn under the cell (`x`, `y`), title row included.
    pub(crate) fn pane_at(&self, x: u16, y: u16) -> Option<PaneId> {
        self.tab
            .arrange(self.ui.tab_area)
            .panes
            .into_iter()
            .find(|(_, r, _)| r.contains(ratatui::layout::Position::new(x, y)))
            .map(|(id, _, _)| id)
    }

    /// The content rectangle of pane `id`, below its title row.
    pub(crate) fn pane_content(&self, id: PaneId) -> Option<Rect> {
        self.tab
            .arrange(self.ui.tab_area)
            .panes
            .into_iter()
            .find(|(p, _, _)| *p == id)
            .map(|(_, r, _)| Rect {
                y: r.y + 1,
                height: r.height.saturating_sub(1),
                ..r
            })
    }

    /// The text areas of pane `id` as it is drawn now.
    pub(crate) fn text_areas_of(&mut self, id: PaneId) -> Vec<crate::windows::selection::TextArea> {
        let Some(content) = self.pane_content(id) else {
            return Vec::new();
        };
        self.pane_text_areas(id, content)
    }

    /// Moves the selection's end to the pointer, held to its text area; a
    /// pointer beyond the area's top or bottom scrolls it on each tick, one
    /// line, or three more than two rows beyond (SLC-2).
    fn extend_selection(
        &mut self,
        mut selection: crate::windows::selection::Selection,
        x: u16,
        y: u16,
    ) {
        let areas = self.text_areas_of(selection.pane);
        let Some(area) = areas.get(selection.area) else {
            return;
        };
        selection.end = area.at(x, y);
        let (top, bottom) = (
            area.rect.y,
            area.rect.y + area.rect.height.saturating_sub(1),
        );
        self.ui.selection_edge = if y < top {
            Some(if top - y > 2 { -3 } else { -1 })
        } else if y > bottom {
            Some(if y - bottom > 2 { 3 } else { 1 })
        } else {
            None
        };
        self.ui.selection = Some(selection);
    }

    /// One tick of a selection held beyond its area's edge (SLC-2): the area
    /// scrolls and the selection's end follows to its edge line.
    pub(crate) fn selection_tick(&mut self) {
        let (Some(lines), Some(mut selection)) = (self.ui.selection_edge, self.ui.selection) else {
            return;
        };
        if !selection.dragging {
            self.ui.selection_edge = None;
            return;
        }
        self.scroll_text_in(selection.pane, selection.area, lines);
        let areas = self.text_areas_of(selection.pane);
        if let Some(area) = areas.get(selection.area) {
            let edge = if lines < 0 {
                area.rect.y
            } else {
                area.rect.y + area.rect.height.saturating_sub(1)
            };
            let x = if lines < 0 {
                area.rect.x
            } else {
                area.rect.x + area.rect.width
            };
            selection.end = area.at(x, edge);
            self.ui.selection = Some(selection);
        }
    }

    /// The release of a drag: the selection stays shown and its text is
    /// copied (SLC-3); a press and release at one place copies nothing.
    fn finish_selection(&mut self) -> bool {
        self.ui.selection_edge = None;
        let Some(mut selection) = self.ui.selection else {
            return false;
        };
        selection.dragging = false;
        if selection.is_empty() {
            self.ui.selection = None;
            return false;
        }
        let areas = self.text_areas_of(selection.pane);
        let Some(area) = areas.get(selection.area) else {
            self.ui.selection = None;
            return false;
        };
        let (start, end) = selection.span(area);
        let text = area.text(start, end);
        selection.words = Some(crate::windows::selection::digest(&text));
        self.ui.selection = Some(selection);
        if !text.is_empty() {
            self.copy_text(&text, "the selection");
        }
        false
    }

    /// Carries out a window command (section 8); false when `action` is
    /// none.
    pub(crate) fn window_command(&mut self, action: &Action) -> bool {
        let area = self.ui.tab_area;
        let step_rows = 2;
        let step_cols = 4;
        match action {
            Action::NavLeft => {
                self.tab.focus_toward(Side::Left, area);
            }
            Action::NavRight => {
                self.tab.focus_toward(Side::Right, area);
            }
            Action::NavUp => {
                self.tab.focus_toward(Side::Top, area);
            }
            Action::NavDown => {
                self.tab.focus_toward(Side::Bottom, area);
            }
            Action::FocusNextPane => self.tab.focus_cycle(true),
            Action::FocusPrevPane => self.tab.focus_cycle(false),
            Action::FocusLastPane => self.tab.focus_last(),
            Action::SplitStacked => self.split_pane(Dir::Col),
            Action::SplitBeside => self.split_pane(Dir::Row),
            Action::ClosePane => self.close_pane(self.focused_pane()),
            Action::OnlyPane => drop(self.tab.only()),
            Action::ZoomPane => self.tab.toggle_zoom(),
            Action::EqualisePanes => self.tab.equalise(),
            Action::PaneTaller | Action::PaneShorter => {
                let side = if self.tab.at_edge(Side::Bottom, area) {
                    Side::Top
                } else {
                    Side::Bottom
                };
                let grow = matches!(action, Action::PaneTaller);
                self.tab
                    .resize(side, if grow { step_rows } else { -step_rows }, area);
            }
            Action::PaneWider | Action::PaneNarrower => {
                let side = if self.tab.at_edge(Side::Right, area) {
                    Side::Left
                } else {
                    Side::Right
                };
                let grow = matches!(action, Action::PaneWider);
                self.tab
                    .resize(side, if grow { step_cols } else { -step_cols }, area);
            }
            Action::ResizeMode => self.ui.resizing = true,
            Action::ResizeModeEnd => self.ui.resizing = false,
            Action::SwapPane => self.tab.swap(),
            Action::RotatePanes => self.tab.rotate(true),
            Action::RotatePanesBack => self.tab.rotate(false),
            Action::MovePaneFarLeft => self.tab.move_to_edge(Side::Left),
            Action::MovePaneFarBottom => self.tab.move_to_edge(Side::Bottom),
            Action::MovePaneFarTop => self.tab.move_to_edge(Side::Top),
            Action::MovePaneFarRight => self.tab.move_to_edge(Side::Right),
            Action::PinPane => self.toggle_pin(),
            Action::OpenMenu => self.open_menu(self.focused_pane(), None),
            Action::Attach => self.open_attach_picker(),
            Action::NextLayout => self.next_layout(),
            Action::SaveLayout => self.save_layout(),
            Action::WorkPlay => self.loop_play(),
            _ => return self.tab_command(action),
        }
        self.follow_chat_focus();
        true
    }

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

#[cfg(test)]
mod tests {
    use std::sync::{mpsc as std_mpsc, Arc, Mutex};

    use crate::app::App;
    use crate::keys::Action;
    use crate::ui::changes_view::FileDiff;
    use crate::windows::view::{Load, Loaded};

    /// A file of a changes answer, named `path`.
    fn file(path: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            added: 1,
            removed: 0,
            reviewed: false,
            hunks: Vec::new(),
            note: None,
        }
    }

    /// SL-SPEC-012 OPEN-1, WIN-7, FOC-2: a view key opens its view beside the
    /// chat with focus; the key again from another pane puts focus on it,
    /// and from the pane itself closes it; focus moves by direction and a
    /// closed pane gives focus back.
    #[tokio::test]
    async fn a_view_key_opens_focuses_and_closes_its_pane() {
        let (mut app, _rx) = App::for_testing();
        assert!(app.chat_has_focus());
        app.dispatch_action(Action::OpenWork);
        assert_eq!(app.focused_view_name(), "work", "opened beside, with focus");
        assert_eq!(app.tab.len(), 2);
        app.dispatch_action(Action::NavLeft);
        assert!(app.chat_has_focus(), "C-w h moves to the chat");
        app.dispatch_action(Action::OpenWork);
        assert_eq!(app.focused_view_name(), "work", "the key again focuses it");
        assert_eq!(app.tab.len(), 2, "and opens no second one");
        app.dispatch_action(Action::OpenWork);
        assert_eq!(app.tab.len(), 1, "from its own pane, the key closes it");
        assert!(app.chat_has_focus(), "focus goes back to the chat");
        app.dispatch_action(Action::ClosePane);
        assert_eq!(app.tab.len(), 1, "the last pane stays");
    }

    /// SL-SPEC-012 WIN-6, WIN-8, WIN-12: a split shows a second view of the
    /// same kind; zoom draws the pane alone and a second zoom ends it.
    #[tokio::test]
    async fn a_split_doubles_the_view_and_zoom_is_undone_by_zoom() {
        let (mut app, _rx) = App::for_testing();
        app.dispatch_action(Action::OpenAttention);
        app.dispatch_action(Action::SplitStacked);
        assert_eq!(app.tab.len(), 3);
        assert_eq!(app.focused_view_name(), "attention");
        app.dispatch_action(Action::ZoomPane);
        let screen = app.screen_text(100, 30);
        assert!(
            !screen.contains("Chat"),
            "zoomed: the chat is not drawn\n{screen}"
        );
        app.dispatch_action(Action::ZoomPane);
        assert!(app.screen_text(100, 30).contains("Chat"), "the zoom ended");
        app.dispatch_action(Action::OnlyPane);
        assert_eq!(app.tab.len(), 1);
        assert_eq!(
            app.focused_view_name(),
            "attention",
            "only keeps the pane in focus"
        );
    }

    /// SL-SPEC-012 RSP-1 to RSP-3, VER-W12: while every load is stuck, the
    /// terminal still takes keys and draws them. Nothing here waits for a
    /// time: the stand-in waits for the test to release it.
    #[tokio::test]
    async fn keys_are_taken_and_drawn_while_every_slow_source_is_stuck() {
        let (mut app, _rx) = App::for_testing();
        let (release, held) = std_mpsc::channel::<()>();
        let held = Arc::new(Mutex::new(held));
        app.background.load_with(Arc::new(move |load| {
            // Stuck until the test releases it.
            let _ = held.lock().expect("the stand-in's gate").recv();
            match load {
                Load::Library | Load::Preview { .. } => Loaded::Library(Vec::new()),
                Load::Changes { .. } => Loaded::Changes(Vec::new()),
            }
        }));
        app.dispatch_action(Action::OpenLibrary);
        app.dispatch_action(Action::OpenChanges);
        app.view_action(Action::ModalCancel);
        assert!(app.view_named("changes").is_none());
        app.dispatch_action(Action::FocusInput);
        for c in "steady".chars() {
            app.dispatch_action(Action::InputChar(c));
        }
        assert!(
            app.screen_text(80, 24).contains("steady"),
            "the word is drawn while the loads are stuck"
        );
        for _ in 0..app.background.outstanding {
            release.send(()).expect("the stand-in waits");
        }
        app.settle_background().await;
    }

    /// SL-SPEC-012 RSP-3, VER-W13: answers that come back out of order show
    /// the newest request's data and never an older one's.
    #[tokio::test]
    async fn only_the_newest_answer_of_a_kind_is_shown() {
        let (mut app, _rx) = App::for_testing();
        let gates: Vec<_> = (0..3).map(|_| std_mpsc::channel::<()>()).collect();
        let (senders, receivers): (Vec<_>, Vec<_>) = gates.into_iter().unzip();
        let receivers = Arc::new(Mutex::new(
            receivers.into_iter().map(Some).collect::<Vec<_>>(),
        ));
        let calls = Arc::new(Mutex::new(0usize));
        app.background.load_with(Arc::new(move |_load| {
            let call = {
                let mut calls = calls.lock().expect("the call count");
                *calls += 1;
                *calls
            };
            let gate = receivers.lock().expect("the gates")[call - 1]
                .take()
                .expect("one gate a call");
            let _ = gate.recv();
            Loaded::Changes(vec![file(&format!("answer-{call}"))])
        }));
        // Three requests of one kind: open, close and open again, twice.
        app.dispatch_action(Action::OpenChanges);
        app.dispatch_action(Action::OpenChanges);
        app.dispatch_action(Action::OpenChanges);
        app.dispatch_action(Action::OpenChanges);
        app.dispatch_action(Action::OpenChanges);
        assert_eq!(app.background.outstanding, 3);
        for i in [2, 0, 1] {
            senders[i].send(()).expect("the stand-in waits");
        }
        app.settle_background().await;
        let screen = app.screen_text(100, 20);
        assert!(screen.contains("answer-3"), "{screen}");
        assert!(
            !screen.contains("answer-1") && !screen.contains("answer-2"),
            "{screen}"
        );
    }
}
