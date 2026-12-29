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
use crate::windows::selection::TextArea;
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
    /// What it shows: the files of `all` that `only` keeps.
    state: ChangesState,
    /// Every file the conversation changed, with its diff.
    all: Vec<crate::ui::changes_view::FileDiff>,
    /// The files of the selection it follows, and the words for it: the
    /// files a step changed (SEL-3). None shows every file.
    only: Option<(String, std::collections::BTreeSet<String>)>,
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
            all: state.files.clone(),
            state,
            only: None,
            loaded: true,
        })
    }

    /// Shows the files of `all` that `only` keeps, the selection held to
    /// them.
    fn show(&mut self) {
        self.state.files = match &self.only {
            Some((_, paths)) => self
                .all
                .iter()
                .filter(|f| paths.contains(&f.path))
                .cloned()
                .collect(),
            None => self.all.clone(),
        };
        self.state.selected = self
            .state
            .selected
            .min(self.state.files.len().saturating_sub(1));
        self.state.hunk = 0;
        self.state.scroll = 0;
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
        let state = match &self.only {
            Some((words, _)) if !state.is_empty() => format!("{state} of {words}"),
            _ => state,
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
        self.all = files;
        self.loaded = true;
        self.show();
        Vec::new()
    }

    /// The files of the selected step, run or tool call, the first one
    /// selected; a selection with no file it shows keeps what it shows
    /// (SEL-3).
    fn follow(&mut self, subject: &sven_interaction::actions::Selection, cx: &ViewContext) {
        use sven_interaction::actions::Selection;
        let Some(snapshot) = cx.snapshot else {
            return;
        };
        let calls = snapshot.calls_of(subject);
        let paths: std::collections::BTreeSet<String> = sven_interaction::changed_files(snapshot)
            .into_iter()
            .filter(|f| f.calls.iter().any(|c| calls.contains(c)))
            .map(|f| f.path)
            .collect();
        if !self.all.iter().any(|f| paths.contains(&f.path)) {
            return;
        }
        let words = match subject {
            Selection::Step { key } => key.step.clone(),
            Selection::Run { run } => format!("run {run}"),
            _ => "the call".into(),
        };
        self.only = Some((words, paths));
        self.state.selected = 0;
        self.show();
    }

    #[cfg(test)]
    fn probe(&self) -> Vec<String> {
        self.state.files.iter().map(|f| f.path.clone()).collect()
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

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<TextArea> {
        if !self.loaded || self.state.files.is_empty() {
            return Vec::new();
        }
        let (list, diff) = crate::ui::changes_view::parts(area);
        vec![
            TextArea {
                rect: list,
                wrapped: Vec::new(),
                lines: self.state.row_texts(list.width, cx.ascii),
                first: self.state.first_row(list.height),
                // The selection and review marks: "> ✓ ".
                indent: 4,
                margins: Vec::new(),
                holes: Vec::new(),
            },
            TextArea {
                rect: diff,
                wrapped: Vec::new(),
                lines: self.state.diff_texts(),
                first: self.state.scroll,
                // The diff's column of `+`, `-` and spaces.
                indent: 1,
                margins: Vec::new(),
                holes: Vec::new(),
            },
        ]
    }

    /// The file's path, its diff and the editor (MNU-6).
    fn menu(
        &self,
        _at: Option<Position>,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Vec<crate::windows::menu::MenuEntry> {
        use crate::windows::menu::MenuEntry;
        let Some(file) = self.state.file() else {
            return Vec::new();
        };
        let diff = file
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n");
        vec![
            MenuEntry::copy("Copy path", file.path.clone(), "the path"),
            MenuEntry::copy("Copy diff", diff, "the diff"),
            MenuEntry::action("Open in editor", Action::ChangesOpenInEditor),
        ]
    }

    /// The selected file's row (VIS-1).
    fn text_cursor(&self, _cx: &ViewContext) -> Option<(usize, crate::windows::selection::At)> {
        Some((
            0,
            crate::windows::selection::At {
                line: self.state.selected,
                column: 0,
            },
        ))
    }

    fn scroll_text(&mut self, index: usize, lines: i32) {
        // The list follows its selection; only the diff scrolls.
        if index == 1 {
            let last = self.state.diff_texts().len().saturating_sub(1);
            self.state.scroll = self
                .state
                .scroll
                .saturating_add_signed(lines as isize)
                .min(last);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::changes_view::{FileDiff, Hunk};
    use crate::views::testing::Context;
    use crate::windows::selection::{text, At};

    fn state() -> ChangesState {
        ChangesState {
            files: vec![FileDiff {
                path: "src/lib.rs".into(),
                added: 1,
                removed: 1,
                reviewed: true,
                hunks: vec![Hunk {
                    start: 3,
                    len: 2,
                    lines: vec![
                        "@@ -3,2 +3,2 @@".into(),
                        " fn run() {".into(),
                        "-    old();".into(),
                        "+    new();".into(),
                    ],
                }],
                note: None,
            }],
            ..ChangesState::default()
        }
    }

    /// TXT-1, TXT-2: the rows and the diff are text areas; the marks of the
    /// list and the diff's `+` and `-` column are not in their text.
    #[test]
    fn the_rows_and_the_diff_are_text_without_their_marks() {
        let view = ChangesView::showing(state());
        let cx = Context::of(sven_interaction::Model::main(
            sven_interaction::Source::Events,
        ));
        let areas = cx.with(|cx| view.text_areas(Rect::new(0, 0, 100, 10), cx));
        assert_eq!(areas.len(), 2);
        assert_eq!(areas[0].lines, vec!["src/lib.rs +1 -1"]);
        assert_eq!(
            areas[0].at(4, 0),
            At { line: 0, column: 0 },
            "past the marks"
        );
        let diff = &areas[1];
        assert!(
            diff.rect.x > areas[0].rect.right(),
            "the areas do not overlap"
        );
        assert_eq!(
            text(
                &diff.lines,
                At { line: 2, column: 0 },
                At {
                    line: 3,
                    column: 20
                }
            ),
            "    old();\n    new();"
        );
    }
}
