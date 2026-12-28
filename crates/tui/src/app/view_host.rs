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

use ratatui::Frame;
use sven_frontend::agent::AgentRequest;
use tokio::sync::mpsc;

use super::App;
use crate::keys::Action;
use crate::ui::FocusPane;
use crate::windows::view::{
    Conversation, Effect, LibraryRequest, Load, Loaded, Reply, View, ViewContext,
};

/// What comes back from work done off the drawing task (SL-SPEC-012 RSP-3).
#[derive(Debug)]
pub(crate) enum Answer {
    /// The answer to a view's load, with its kind and the generation of its
    /// request.
    Loaded {
        kind: &'static str,
        generation: u64,
        answer: Loaded,
    },
    /// What a request of the library did to the store, or why not.
    Library(Result<String, String>),
    /// The digest of the version of a file the person reviewed.
    Reviewed {
        path: String,
        sha256: Option<String>,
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
    /// The generation of the newest load of each kind; an older answer is
    /// dropped.
    newest: std::collections::HashMap<&'static str, u64>,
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

    /// Runs `work` on a blocking worker and sends its answer back.
    fn spawn(&mut self, work: impl FnOnce() -> Answer + Send + 'static) {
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
    /// Opens the view registered as `name` (OPEN-1 in one pane: the view is
    /// shown; its key again while it shows closes it).
    pub(crate) async fn open_view(&mut self, name: &str) {
        if self.ui.view.as_ref().is_some_and(|v| v.name() == name) {
            self.ui.view = None;
            return;
        }
        let Some(mut view) = self.views.make(name) else {
            return;
        };
        let effects = self.with_view(view.as_mut(), |v, cx| v.opened(cx));
        self.ui.view = Some(view);
        Box::pin(self.apply_effects(effects)).await;
    }

    /// Starts `load` off the drawing task, as the newest of its kind.
    fn start_load(&mut self, load: Load) {
        let kind = match &load {
            Load::Changes { .. } => "changes",
            Load::Library => "library",
            Load::Preview { .. } => "preview",
        };
        self.background.sent += 1;
        let generation = self.background.sent;
        self.background.newest.insert(kind, generation);
        let loader = self.background.loader.clone();
        self.background.spawn(move || Answer::Loaded {
            kind,
            generation,
            answer: loader(load),
        });
    }

    /// Changes saved conversations: an open one is renamed and labelled in
    /// the terminal at once, so its next save keeps the change; the files
    /// are written off the drawing task.
    fn change_library(&mut self, request: LibraryRequest) {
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

    /// A key map action for the view that shows, as a key in it raises
    /// (the palette and the slash commands reach a view this way).
    pub(crate) async fn view_action(&mut self, action: Action) -> bool {
        let Some(mut view) = self.ui.view.take() else {
            return false;
        };
        let reply = self.with_view(view.as_mut(), |v, cx| v.act(&action, cx));
        self.ui.view = Some(view);
        match reply {
            Reply::Took(effects) => self.apply_effects(effects).await,
            Reply::NotMine => false,
        }
    }

    /// Takes one answer of the work done off the drawing task.
    pub(crate) async fn receive_background(&mut self, answer: Answer) {
        self.background.outstanding = self.background.outstanding.saturating_sub(1);
        match answer {
            Answer::Loaded {
                kind,
                generation,
                answer,
            } => {
                // Only the newest request's answer of its kind is shown
                // (RSP-3).
                if self.background.newest.get(kind) != Some(&generation) {
                    return;
                }
                let Some(mut view) = self.ui.view.take() else {
                    return;
                };
                let effects = view.loaded(answer);
                self.ui.view = Some(view);
                Box::pin(self.apply_effects(effects)).await;
            }
            Answer::Library(outcome) => {
                self.ui
                    .push_toast(crate::ui::toast::Toast::info(match outcome {
                        Ok(done) => done,
                        Err(why) => format!("not done: {why}"),
                    }));
                if self.ui.view.as_ref().is_some_and(|v| v.name() == "library") {
                    self.start_load(Load::Library);
                }
            }
            Answer::Reviewed { path, sha256 } => {
                let Some(tx) = self.agent.tx.clone() else {
                    return;
                };
                if tx
                    .send(AgentRequest::MarkReviewed { path, sha256 })
                    .await
                    .is_err()
                {
                    self.agent.notice = Some("warning: the agent session has stopped".into());
                }
            }
        }
    }

    /// Lends `view` a context built from the application, for one call.
    pub(crate) fn with_view<R>(
        &self,
        view: &mut dyn View,
        work: impl FnOnce(&mut dyn View, &ViewContext) -> R,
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
        };
        work(view, &cx)
    }

    /// Draws the view that shows over the whole frame.
    pub(crate) fn draw_shown_view(&mut self, frame: &mut Frame) {
        let Some(mut view) = self.ui.view.take() else {
            return;
        };
        let area = frame.area();
        self.ui.view_area = area;
        let cursor = self.with_view(view.as_mut(), |v, cx| {
            v.draw(area, frame.buffer_mut(), cx, true)
        });
        if let Some(pos) = cursor {
            frame.set_cursor_position(pos);
        }
        self.ui.view = Some(view);
    }

    /// A key while a view shows: `None` when none shows, else whether to
    /// quit. The view's scope is in force alone, as it was for the
    /// full-screen views (KEYW-3 adds the global scope with panes).
    pub(crate) async fn shown_view_key(&mut self, k: &crossterm::event::KeyEvent) -> Option<bool> {
        let scope = self.ui.view.as_ref()?.scope();
        if let Some(action) = self.overlay_key(k, scope) {
            let mut view = self.ui.view.take()?;
            let reply = self.with_view(view.as_mut(), |v, cx| v.act(&action, cx));
            self.ui.view = Some(view);
            if let Reply::Took(effects) = reply {
                return Some(self.apply_effects(effects).await);
            }
        }
        Some(false)
    }

    /// Carries out what a view asked (VIEW-4); whether to quit.
    pub(crate) async fn apply_effects(&mut self, effects: Vec<Effect>) -> bool {
        for effect in effects {
            match effect {
                Effect::Close => self.ui.view = None,
                Effect::OpenView(name) => Box::pin(self.open_view(name)).await,
                Effect::Write(text) => {
                    if let Some(text) = text {
                        self.input.cursor = text.len();
                        self.input.buffer = text;
                    }
                    self.ui.focus = FocusPane::Input;
                }
                Effect::Toast(text) => self.ui.push_toast(crate::ui::toast::Toast::info(text)),
                Effect::Do(action) => {
                    if Box::pin(self.dispatch(action)).await {
                        return true;
                    }
                }
                Effect::Load(load) => self.start_load(load),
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
                Effect::OpenSaved(entry) => {
                    let id = self.sessions.ensure_registered(*entry.0);
                    self.switch_session(id).await;
                }
                Effect::Library(request) => self.change_library(request),
                Effect::Copy { text, what } => {
                    crate::app::chat_ops::osc52_copy(&text);
                    self.ui.push_toast(crate::ui::toast::Toast::success(format!(
                        "Copied {what} to the clipboard"
                    )));
                }
                Effect::ShowConversation(id) => {
                    if id != self.sessions.active_id {
                        self.switch_session(id).await;
                    }
                }
            }
        }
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
        app.dispatch_action(Action::OpenLibrary).await;
        app.dispatch_action(Action::OpenChanges).await;
        app.view_action(Action::ModalCancel).await;
        assert!(app.ui.view.is_none());
        app.dispatch_action(Action::FocusInput).await;
        for c in "steady".chars() {
            app.dispatch_action(Action::InputChar(c)).await;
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
        app.dispatch_action(Action::OpenChanges).await;
        app.dispatch_action(Action::OpenChanges).await;
        app.dispatch_action(Action::OpenChanges).await;
        app.dispatch_action(Action::OpenChanges).await;
        app.dispatch_action(Action::OpenChanges).await;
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
