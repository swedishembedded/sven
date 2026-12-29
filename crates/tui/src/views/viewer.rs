// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The viewer: one document in full, read as in `less` (SL-SPEC-012
//! REG-3). It shows the conversation's transcript as it grows, or a fixed
//! document (a notice, the skills, a tool's output) under the name
//! `inspector`. Each viewer has its own search (VIEW-2): a search in one
//! never moves another or the chat.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};

use crate::chat::search::SearchState;
use crate::keymap::Scope;
use crate::keys::Action;
use crate::pager::{PagerAction, PagerOverlay};
use crate::ui::SearchBar;
use crate::windows::view::{Effect, Reply, Title, View, ViewContext};

/// What a viewer shows.
enum Source {
    /// The conversation's transcript, as it grows.
    Transcript,
    /// A document that does not change.
    Fixed,
}

/// The viewer and the inspector: a pager and its own search.
pub(crate) struct ViewerView {
    name: &'static str,
    pager: PagerOverlay,
    source: Source,
    search: SearchState,
}

impl ViewerView {
    /// The transcript, scrolled to `line` when given (the chat's search
    /// match), else to its end.
    pub(crate) fn transcript(line: Option<usize>) -> Box<dyn View> {
        let mut pager = PagerOverlay::new(Vec::new());
        if let Some(line) = line {
            pager.scroll_to_line(line);
        }
        Box::new(Self {
            name: "viewer",
            pager,
            source: Source::Transcript,
            search: SearchState::default(),
        })
    }

    /// The transcript at its end (the registered maker).
    pub(crate) fn boxed() -> Box<dyn View> {
        Self::transcript(None)
    }

    /// A fixed document: a notice with a link to copy, a tool's output.
    pub(crate) fn document(pager: PagerOverlay) -> Box<dyn View> {
        Box::new(Self {
            name: "viewer",
            pager,
            source: Source::Fixed,
            search: SearchState::default(),
        })
    }

    /// An inspector page: the skills, the agents, the context, a card.
    pub(crate) fn inspector(overlay: crate::ui::InspectorOverlay) -> Box<dyn View> {
        Box::new(Self {
            name: "inspector",
            pager: overlay.pager,
            source: Source::Fixed,
            search: SearchState::default(),
        })
    }

    fn rematch(&mut self) {
        self.search.update_matches(&self.pager.cloned_lines());
        if let Some(line) = self.search.current_line() {
            self.pager.scroll_to_line(line);
        }
    }

    fn step_match(&mut self, forward: bool) {
        let count = self.search.matches.len();
        if count == 0 {
            return;
        }
        self.search.current = if forward {
            (self.search.current + 1) % count
        } else {
            self.search.current.checked_sub(1).unwrap_or(count - 1)
        };
        if let Some(line) = self.search.current_line() {
            self.pager.scroll_to_line(line);
        }
    }

    /// An action while the search bar is open.
    fn search_action(&mut self, action: &Action) -> Reply {
        match action {
            Action::SearchInput(c) => {
                self.search.query.push(*c);
                self.rematch();
            }
            Action::SearchBackspace => {
                self.search.query.pop();
                self.rematch();
            }
            Action::SearchNextMatch => self.step_match(true),
            Action::SearchPrevMatch => self.step_match(false),
            Action::SearchClose => {
                self.search.active = false;
                if let Some(line) = self.search.current_line() {
                    self.pager.scroll_to_line(line);
                }
            }
            _ => {}
        }
        Reply::took()
    }
}

impl View for ViewerView {
    fn name(&self) -> &'static str {
        self.name
    }

    fn title(&self, _cx: &ViewContext) -> Title {
        Title {
            name: self.name.into(),
            state: format!(
                "{} · {}%",
                self.pager.title().to_lowercase(),
                self.pager.percent()
            ),
            lit: false,
        }
    }

    fn hints(&self) -> &'static [(Action, &'static str)] {
        if self.pager.copies() {
            &[
                (Action::PagerCopy, "copy"),
                (Action::PagerSearch, "search"),
                (Action::PagerClose, "close"),
            ]
        } else {
            &[
                (Action::PagerHalfDown, "half page"),
                (Action::PagerSearch, "search"),
                (Action::PagerClose, "close"),
            ]
        }
    }

    fn min_size(&self) -> (u16, u16) {
        (20, 3)
    }

    fn scope(&self) -> Scope {
        if self.search.active {
            Scope::Search
        } else {
            Scope::Pager
        }
    }

    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        _focused: bool,
    ) -> Option<Position> {
        if matches!(self.source, Source::Transcript) {
            self.pager.set_lines(cx.transcript.clone());
        }
        self.pager.render(
            area,
            buf,
            &self.search.matches,
            self.search.current,
            &self.search.query,
            self.search.regex.as_ref(),
        );
        if self.search.active {
            let bar = Rect::new(
                area.x,
                area.y + area.height.saturating_sub(1),
                area.width,
                1,
            );
            SearchBar {
                query: &self.search.query,
                match_count: self.search.matches.len(),
                current_match: self.search.current,
            }
            .render(bar, buf);
        }
        None
    }

    fn act(&mut self, action: &Action, _cx: &ViewContext) -> Reply {
        if self.search.active {
            return self.search_action(action);
        }
        match self.pager.apply(action) {
            PagerAction::Close => return Reply::effect(Effect::Close),
            PagerAction::OpenSearch | PagerAction::OpenSearchBackward => {
                let backward = matches!(action, Action::PagerSearchBackward);
                self.search.query.clear();
                self.search.current = 0;
                self.search.update_matches(&self.pager.cloned_lines());
                if backward && !self.search.matches.is_empty() {
                    self.search.current = self.search.matches.len() - 1;
                }
                self.search.active = true;
            }
            PagerAction::SearchNext => self.step_match(true),
            PagerAction::SearchPrev => self.step_match(false),
            PagerAction::Copy(text) => {
                return Reply::effect(Effect::Copy {
                    text,
                    what: "the link",
                });
            }
            PagerAction::Handled => {}
        }
        Reply::took()
    }

    #[cfg(test)]
    fn probe(&self) -> Vec<String> {
        self.pager
            .cloned_lines()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    fn text_areas(
        &self,
        area: Rect,
        _cx: &ViewContext,
    ) -> Vec<crate::windows::selection::TextArea> {
        let lines = self.pager.cloned_lines();
        vec![crate::windows::selection::TextArea {
            rect: area,
            wrapped: lines.iter().map(crate::markdown::goes_on).collect(),
            lines: lines.iter().map(ToString::to_string).collect(),
            first: self.pager.first_shown(),
            indent: 0,
            margins: Vec::new(),
            holes: Vec::new(),
        }]
    }

    fn scroll_text(&mut self, _index: usize, lines: i32) {
        if lines < 0 {
            self.pager.scroll_up(lines.unsigned_abs() as usize);
        } else {
            self.pager.scroll_down(lines as usize);
        }
    }

    fn mouse(
        &mut self,
        event: &crossterm::event::MouseEvent,
        _area: Rect,
        _cx: &ViewContext,
    ) -> Reply {
        use crossterm::event::MouseEventKind;
        match event.kind {
            MouseEventKind::ScrollUp => self.pager.scroll_up(3),
            MouseEventKind::ScrollDown => self.pager.scroll_down(3),
            _ => return Reply::NotMine,
        }
        Reply::took()
    }
}
