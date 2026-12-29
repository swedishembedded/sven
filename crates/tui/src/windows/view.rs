// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The view contract (SL-SPEC-012 section 6.1): the one way the window
//! system uses a view. A view owns its state (its cursor, its scroll, its
//! search), reads the application only through a read-only [`ViewContext`],
//! and changes it only by the [`Effect`]s it returns. The window system
//! knows this trait and no concrete view (ARC-2).

use std::time::Instant;

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
};
use sven_session_store::SessionId;

use crate::keymap::{Keymap, Scope};
use crate::keys::Action;

/// The words for a pane's title rule and for its collapsed bar: the name as
/// shown and the state in a few words ("1 needs you"). The state can be
/// empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Title {
    pub name: String,
    pub state: String,
    /// Lit when the tab has one pane: the chat lights its rule while its
    /// transcript has focus, as it always did.
    pub lit: bool,
}

/// One open conversation as a view that shows every conversation reads it.
pub(crate) struct Conversation<'a> {
    pub id: &'a SessionId,
    pub title: &'a str,
    pub snapshot: &'a sven_interaction::Snapshot,
}

/// What a view may read (VIEW-3). It is built for one frame or one key and
/// lent read-only: a view keeps nothing of it.
pub(crate) struct ViewContext<'a> {
    pub keymap: &'a Keymap,
    /// Borders and marks in ASCII.
    pub ascii: bool,
    pub now: Instant,
    /// The tab's subject: the conversation a view that shows one
    /// conversation draws.
    pub subject: Option<&'a SessionId>,
    /// The subject's snapshot of the interaction model.
    pub snapshot: Option<&'a sven_interaction::Snapshot>,
    /// Every open conversation, in the library's order.
    pub conversations: &'a [Conversation<'a>],
    /// The animation clock's frame, for a spinner.
    pub anim_frame: u8,
    /// The directory sven works in: where the paths of changed files are
    /// read.
    pub workdir: &'a std::path::Path,
    /// The subject's transcript as the chat draws it, for the viewer.
    pub transcript: &'a crate::markdown::StyledLines,
    /// What the chat view draws and in which scopes it takes keys: the one
    /// conversation the application holds, until each chat view holds its
    /// own (SL-SPEC-012 ARC-6, W6). Only the chat view reads it.
    pub chat: Option<&'a dyn ChatSurface>,
}

/// The conversation's column as the application draws it: the transcript,
/// the attention line, the queue, the input box and the search bar. It is
/// lent to the chat view, which has no state of its own until W6 (ARC-6).
pub(crate) trait ChatSurface {
    /// Draws the column into `area`, below the pane's title row; returns
    /// the terminal's cursor when the column shows one in a pane in focus.
    fn draw_column(&self, area: Rect, buf: &mut Buffer, focused: bool) -> Option<Position>;
    /// The words of the pane's title rule.
    fn chat_title(&self) -> Title;
    /// The scopes in force for a key in the chat, highest first: the input
    /// box, the transcript, the queue, the search bar or an edit.
    fn chat_scopes(&self) -> &'static [Scope];
    /// The text areas of the column drawn into `area` (TXT-1).
    fn text_areas(&self, area: Rect) -> Vec<crate::windows::selection::TextArea>;
    /// Where a selection by keys starts in the column (VIS-1).
    fn text_cursor(&self) -> (usize, crate::windows::selection::At);
}

impl ViewContext<'_> {
    /// The written keys of `action` in `scope`, for a hint or a line that
    /// names a key (STA-1, PH-2).
    pub(crate) fn key(&self, scope: Scope, action: &Action) -> Option<String> {
        self.keymap.keys_for(scope, action)
    }

    /// The hint line of `scope` from its (action, words) pairs, in order,
    /// leaving out an action that has no key.
    pub(crate) fn hint(&self, scope: Scope, pairs: &[(Action, &str)]) -> String {
        pairs
            .iter()
            .filter_map(|(action, words)| self.key(scope, action).map(|k| format!("{k} {words}")))
            .collect::<Vec<_>>()
            .join("  ")
    }
}

/// What a view has to show when it has no content (SL-SPEC-012 PH-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stand {
    /// It asked for data and has no answer yet.
    Loading,
    /// The data came and holds nothing for it.
    Empty,
    /// The data cannot come.
    Unavailable,
}

impl Stand {
    /// The state in a word, for a collapsed pane's title (PH-4).
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Empty => "empty",
            Self::Unavailable => "not available",
        }
    }
}

/// A view's placeholder: what it shows when there is something, and the
/// action a person can take now, named by its action so its key is read
/// from the key map (PH-2).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Placeholder {
    pub stand: Stand,
    pub what: String,
    pub next: Option<Next>,
}

/// The second line of a placeholder.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Next {
    /// What a person can do, then the key of `action` in `scope`.
    Do {
        words: String,
        action: Action,
        scope: Scope,
    },
    /// Words alone.
    Say(String),
}

/// A request for data that is slow to get (RSP-3): the application carries
/// it out off the drawing task and gives the answer to the view that asked,
/// unless that view asked again since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Load {
    /// The diffs of `files` in the working directory `root`.
    Changes {
        root: std::path::PathBuf,
        files: Vec<sven_interaction::ChangedFile>,
    },
    /// The saved conversations, newest first.
    Library,
    /// What a saved conversation's file says: its goal and latest words.
    Preview { entry: Entry },
}

/// A saved conversation as the store lists it, compared by its id and file.
#[derive(Debug, Clone)]
pub(crate) struct Entry(pub Box<sven_session_store::UnifiedSessionEntry>);

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.0.session_id == other.0.session_id && self.0.path == other.0.path
    }
}

impl Eq for Entry {}

/// The answer to a [`Load`].
#[derive(Debug, Clone)]
pub(crate) enum Loaded {
    Changes(Vec<crate::ui::changes_view::FileDiff>),
    Library(Vec<sven_session_store::UnifiedSessionEntry>),
    /// The account's conversations on the server, or why they could not be
    /// listed (TUI-26).
    Service(Result<Vec<sven_session_store::UnifiedSessionEntry>, String>),
    Preview {
        id: String,
        lines: Vec<String>,
    },
}

/// A saved conversation as the library acts on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Saved {
    pub id: String,
    pub path: std::path::PathBuf,
    /// Saved in the old format: it is changed once it is reopened.
    pub legacy: bool,
    pub title: String,
}

/// What the library asks of the store, on saved conversations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LibraryRequest {
    Rename {
        entry: Saved,
        title: String,
    },
    /// Set the labels of each target, or with `bulk` add them to its own.
    Label {
        targets: Vec<Saved>,
        labels: Vec<String>,
        bulk: bool,
    },
    Fork {
        entry: Saved,
    },
    Delete {
        targets: Vec<Saved>,
    },
    /// Archive each target, or take it out of the archive: a conversation of
    /// a server (ARC-3).
    Archive {
        targets: Vec<Saved>,
        archived: bool,
    },
}

/// What a view asks the application to do (VIEW-4). The set is closed: a
/// view changes nothing else.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Effect {
    /// Close the pane of this view.
    Close,
    /// Open the view registered under this name, as its key does.
    OpenView(&'static str),
    /// Put focus on the input box of the source chat, with this text in it
    /// when given (steer, a new goal, a comment on a hunk).
    Write(Option<String>),
    /// A notice for the person.
    Toast(String),
    /// Carry out an action of the key map on the application: an action of
    /// the agent (stop it), of the mode or of the session.
    Do(Action),
    /// Show this conversation in the source chat.
    ShowConversation(SessionId),
    /// Show the session of the subagent with this handle in the source
    /// chat.
    ShowAgent(String),
    /// Get slow data; the answer comes back by `View::loaded`.
    Load(Load),
    /// Record that the person reviewed the changed file at `path` under
    /// `root`, with the version they saw.
    Reviewed {
        root: std::path::PathBuf,
        path: String,
    },
    /// Open `path` at `line` in the person's editor.
    Edit {
        path: std::path::PathBuf,
        line: usize,
    },
    /// Open a saved conversation in a chat pane beside the pane in focus
    /// (OPEN-7, `Enter` in the library).
    OpenSaved(Entry),
    /// Show `text` in the viewer under `title`.
    Show { title: String, text: String },
    /// Write `text` to a file the person chooses (CPY-3).
    SaveText { text: String },
    /// Export the saved conversation `id`, titled `title`, as ATIF to a file
    /// the person chooses (FDL-5).
    ExportConversation { id: String, title: String },
    /// Show the saved conversation in the chat pane the person came from
    /// (OPEN-7, `e` in the library).
    ShowSaved(Entry),
    /// Change saved conversations in the store.
    Library(LibraryRequest),
    /// Copy `text` to the person's clipboard, and say that `what` was
    /// copied (CPY-1, CPY-4).
    Copy { text: String, what: &'static str },
    /// A person's request of the conversation's loop (SL-SPEC-014 TRM-4).
    Loop(sven_frontend::LoopAction),
}

/// How a view answered an action, typed text or a mouse event.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Reply {
    /// The view does not take it: the window system or the application
    /// handles it (ARC-3).
    NotMine,
    /// The view took it, with what it asks of the application.
    Took(Vec<Effect>),
}

impl Reply {
    /// Taken, with no effect beyond the view's own state.
    pub(crate) fn took() -> Self {
        Self::Took(Vec::new())
    }

    /// Taken, with one effect.
    pub(crate) fn effect(effect: Effect) -> Self {
        Self::Took(vec![effect])
    }
}

/// One kind of content in a pane: the chat, the work view, the changes view
/// (VIEW-1). Every member but the first five has a default, so a simple view
/// implements little.
pub(crate) trait View: Send {
    /// The registered name.
    fn name(&self) -> &'static str;

    /// The words of the title rule and the collapsed bar.
    fn title(&self, cx: &ViewContext) -> Title;

    /// The smallest content area, in columns and rows, in which the view is
    /// useful.
    fn min_size(&self) -> (u16, u16);

    /// The key scope in force in the view now.
    fn scope(&self) -> Scope;

    /// The scopes in force for a key in the view, highest first: its own
    /// and then the global scope (KEYW-3).
    fn scopes(&self, _cx: &ViewContext) -> Vec<Scope> {
        if self.scope() == Scope::Resize {
            return vec![Scope::Resize];
        }
        vec![self.scope(), Scope::Global]
    }

    /// Draws into `area` and nowhere else; returns where the terminal's
    /// cursor goes when the view shows one.
    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        focused: bool,
    ) -> Option<Position>;

    /// A key map action.
    fn act(&mut self, action: &Action, cx: &ViewContext) -> Reply;

    /// What the view asks for when it opens: the data it loads.
    fn opened(&mut self, _cx: &ViewContext) -> Vec<Effect> {
        Vec::new()
    }

    /// The answer to the newest load of its kind this view asked for, and
    /// what the view asks next.
    fn loaded(&mut self, _answer: Loaded) -> Vec<Effect> {
        Vec::new()
    }

    /// What a test reads of the view's content, as lines.
    #[cfg(test)]
    fn probe(&self) -> Vec<String> {
        Vec::new()
    }

    /// The rectangles of `area` that show text a person can select, as text
    /// (TXT-1, TXT-2). Default: none.
    fn text_areas(
        &self,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Vec<crate::windows::selection::TextArea> {
        Vec::new()
    }

    /// Where a selection by keys starts (VIS-1): a text area and a position
    /// in its text at the view's cursor. Default: none, the start of the
    /// first line the first area shows.
    fn text_cursor(&self, _cx: &ViewContext) -> Option<(usize, crate::windows::selection::At)> {
        None
    }

    /// Scrolls the text area `index` by `lines` (down when positive), for a
    /// selection held at its edge (SLC-2).
    fn scroll_text(&mut self, _index: usize, _lines: i32) {}

    /// The selection its cursor is on, published as the tab's subject
    /// when the person moved that cursor (SEL-1). Default: none.
    fn selection(&self, _cx: &ViewContext) -> Option<sven_interaction::actions::Selection> {
        None
    }

    /// Shows the tab's subject, the selection a person made in another
    /// pane (SEL-2, SEL-3). A view that cannot show it keeps what it shows.
    /// It moves no focus and publishes nothing in return (SEL-5). Default:
    /// nothing.
    fn follow(&mut self, _subject: &sven_interaction::actions::Selection, _cx: &ViewContext) {}

    /// The entries of the menu for the thing at `at` in `area`, or at the
    /// view's cursor when `at` is none (MNU-1, MNU-2, MNU-6). Default: no
    /// menu.
    fn menu(
        &self,
        _at: Option<ratatui::layout::Position>,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Vec<crate::windows::menu::MenuEntry> {
        Vec::new()
    }

    /// The conversation the view keeps as its own, when it keeps one: a
    /// chat opened for a conversation, or bound to the one it showed when
    /// another took the input (ARC-6, OPEN-6). Default: none, the view
    /// shows the conversation in use.
    fn conversation(&self) -> Option<&sven_session_store::SessionId> {
        None
    }

    /// Makes `id` the conversation the view keeps as its own (ARC-6). A
    /// view that shows no conversation of its own ignores it.
    fn keep_conversation(&mut self, _id: sven_session_store::SessionId) {}

    /// Whether the view holds something that waits for the person: a tab
    /// that does not show marks it (TAB-3). Default: nothing waits.
    fn waits(&self, _cx: &ViewContext) -> bool {
        false
    }

    /// A click, a drag or the wheel inside the view's area.
    fn mouse(
        &mut self,
        _event: &crossterm::event::MouseEvent,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Reply {
        Reply::NotMine
    }

    /// What it has to show when it has no content; the window system then
    /// draws the placeholder instead of calling `draw` (PH-1).
    fn placeholder(&self, _cx: &ViewContext) -> Option<Placeholder> {
        None
    }

    /// The few actions whose keys the status line shows, most important
    /// first.
    fn hints(&self) -> &'static [(Action, &'static str)] {
        &[]
    }
}
