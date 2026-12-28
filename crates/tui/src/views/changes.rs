// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements review of the changes autonomous agents
// make, for its clients. If your team needs expertise in reviewing agent
// work at the keyboard then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The changes view (SL-SPEC-004 TUI-20, TUI-21): the files the
//! conversation changed, each with its diff against the last commit, read
//! hunk by hunk. A comment names the hunk in the input box; a file is marked
//! reviewed with the version seen; `e` opens it in the person's editor. The
//! diffs are read off the drawing task (SL-SPEC-012 RSP-3): the view asks
//! for them when it opens and draws what it has.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};

use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::changes_view::{ChangesState, ChangesView as Diffs};
use crate::windows::view::{
    Effect, Load, Loaded, Next, Placeholder, Reply, Stand, Title, View, ViewContext,
};

const HINTS: &[(Action, &str)] = &[
    (Action::ChangesNextHunk, "next hunk"),
    (Action::ChangesComment, "comment"),
    (Action::ChangesMarkReviewed, "reviewed"),
    (Action::ChangesOpenInEditor, "editor"),
    (Action::ModalCancel, "close"),
];

/// The changes view: the files and the reader's place in them.
#[derive(Debug, Default)]
pub(crate) struct ChangesView {
    state: ChangesState,
    /// The diffs came: until then the view says it loads.
    loaded: bool,
}

impl ChangesView {
    pub(crate) fn boxed() -> Box<dyn View> {
        Box::new(Self::default())
    }

    /// A view that shows `state` as it is (the snapshot tests and the
    /// demonstration screenshots).
    #[cfg(test)]
    pub(crate) fn showing(state: ChangesState) -> Box<dyn View> {
        Box::new(Self {
            state,
            loaded: true,
        })
    }

    /// Comment: a message that names the file and the lines of the hunk,
    /// for the person to finish and send. Sent while the agent works, it
    /// steers the running answer.
    fn comment(&self) -> Option<String> {
        let file = self.state.file()?;
        let at = match self.state.current_hunk() {
            Some(h) if h.len > 1 => {
                format!("{} lines {}-{}", file.path, h.start, h.start + h.len - 1)
            }
            Some(h) => format!("{} line {}", file.path, h.start),
            None => file.path.clone(),
        };
        Some(format!("About {at}: "))
    }
}

impl View for ChangesView {
    fn name(&self) -> &'static str {
        "changes"
    }

    fn title(&self, _cx: &ViewContext) -> Title {
        let files = self.state.files.len();
        let reviewed = self.state.files.iter().filter(|f| f.reviewed).count();
        let state = match (files, reviewed) {
            (0, _) => String::new(),
            (1, 0) => "1 file".into(),
            (n, 0) => format!("{n} files"),
            (n, r) => format!("{n} files, {r} reviewed"),
        };
        Title {
            name: "changes".into(),
            state,
            lit: false,
        }
    }

    fn min_size(&self) -> (u16, u16) {
        (40, 6)
    }

    fn scope(&self) -> Scope {
        Scope::Changes
    }

    fn hints(&self) -> &'static [(Action, &'static str)] {
        HINTS
    }

    fn placeholder(&self, _cx: &ViewContext) -> Option<Placeholder> {
        if !self.loaded {
            return Some(Placeholder {
                stand: Stand::Loading,
                what: "changes: loading".into(),
                next: None,
            });
        }
        self.state.files.is_empty().then(|| Placeholder {
            stand: Stand::Empty,
            what: "Files that the agent changes show here, with their diffs.".into(),
            next: Some(Next::Say(
                "Nothing has changed since the conversation started.".into(),
            )),
        })
    }

    fn opened(&mut self, cx: &ViewContext) -> Vec<Effect> {
        self.state.root = cx.workdir.to_path_buf();
        let files = cx
            .snapshot
            .map(sven_interaction::changed_files)
            .unwrap_or_default();
        vec![Effect::Load(Load::Changes {
            root: self.state.root.clone(),
            files,
        })]
    }

    fn loaded(&mut self, answer: Loaded) -> Vec<Effect> {
        let Loaded::Changes(files) = answer else {
            return Vec::new();
        };
        self.state.files = files;
        self.loaded = true;
        self.state.selected = self
            .state
            .selected
            .min(self.state.files.len().saturating_sub(1));
        self.state.hunk = 0;
        self.state.scroll = 0;
        Vec::new()
    }

    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        _focused: bool,
    ) -> Option<Position> {
        Diffs {
            state: &self.state,
            ascii: cx.ascii,
        }
        .render(area, buf);
        None
    }

    fn act(&mut self, action: &Action, _cx: &ViewContext) -> Reply {
        let state = &mut self.state;
        let hunks = state.file().map_or(0, |f| f.hunks.len());
        match action {
            Action::ModalCancel => return Reply::effect(Effect::Close),
            Action::ModalUp | Action::ModalDown => {
                state.selected = if *action == Action::ModalUp {
                    state.selected.saturating_sub(1)
                } else {
                    (state.selected + 1).min(state.files.len().saturating_sub(1))
                };
                state.hunk = 0;
                state.scroll = 0;
            }
            Action::ChangesNextHunk if state.hunk + 1 < hunks => {
                state.hunk += 1;
                state.scroll = state.hunk_offset();
            }
            Action::ChangesPrevHunk => {
                state.hunk = state.hunk.saturating_sub(1);
                state.scroll = state.hunk_offset();
            }
            Action::PagerPageDown => state.scroll += 10,
            Action::PagerPageUp => state.scroll = state.scroll.saturating_sub(10),
            Action::ChangesComment => {
                if let Some(text) = self.comment() {
                    return Reply::Took(vec![Effect::Close, Effect::Write(Some(text))]);
                }
            }
            Action::ChangesMarkReviewed => {
                if let Some(file) = state.files.get_mut(state.selected) {
                    file.reviewed = true;
                    return Reply::effect(Effect::Reviewed {
                        root: state.root.clone(),
                        path: file.path.clone(),
                    });
                }
            }
            Action::ChangesOpenInEditor => {
                if let Some(file) = state.file() {
                    let line = state.current_hunk().map_or(1, |h| h.start.max(1));
                    return Reply::effect(Effect::Edit {
                        path: state.root.join(&file.path),
                        line,
                    });
                }
            }
            _ => {}
        }
        Reply::took()
    }
}
