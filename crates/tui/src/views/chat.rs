// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements terminal interfaces whose every view works
// in any pane, for its clients. If your team needs expertise in extensible
// terminal user interfaces then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The chat as a view like any other (SL-SPEC-012 D-02): it can be split,
//! moved, zoomed and closed. Until each chat view holds its conversation's
//! presentation (W6, ARC-6), it draws the column the application holds and
//! leaves its keys to the application: closing it stops nothing, the
//! conversation goes on.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
};

use crate::keymap::Scope;
use crate::keys::Action;
use crate::windows::view::{Reply, Title, View, ViewContext};

/// The chat view: the conversation it keeps, once it keeps one (ARC-6).
/// Until then it shows the conversation in use; the host binds it to that
/// conversation before another chat pane takes the input.
#[derive(Debug, Default)]
pub(crate) struct ChatView {
    conversation: Option<sven_session_store::SessionId>,
}

impl ChatView {
    pub(crate) fn boxed() -> Box<dyn View> {
        Box::new(Self::default())
    }

    /// A chat of the conversation `id` (OPEN-7, RST-13).
    pub(crate) fn of(id: sven_session_store::SessionId) -> Box<dyn View> {
        Box::new(Self {
            conversation: Some(id),
        })
    }
}

impl View for ChatView {
    fn name(&self) -> &'static str {
        "chat"
    }

    fn title(&self, cx: &ViewContext) -> Title {
        cx.chat.map(|c| c.chat_title()).unwrap_or(Title {
            name: "Chat".into(),
            state: String::new(),
            lit: false,
        })
    }

    fn conversation(&self) -> Option<&sven_session_store::SessionId> {
        self.conversation.as_ref()
    }

    fn keep_conversation(&mut self, id: sven_session_store::SessionId) {
        self.conversation = Some(id);
    }

    /// The conversation it shows waits for the person.
    fn waits(&self, cx: &ViewContext) -> bool {
        cx.snapshot.is_some_and(|s| !s.attention.is_empty())
    }

    /// Three rows of transcript and three of input (FOLD-6).
    fn min_size(&self) -> (u16, u16) {
        (30, 6)
    }

    fn scope(&self) -> Scope {
        Scope::Chat
    }

    fn scopes(&self, cx: &ViewContext) -> Vec<Scope> {
        cx.chat.map_or_else(
            || vec![Scope::Chat, Scope::Global],
            |c| c.chat_scopes().to_vec(),
        )
    }

    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        focused: bool,
    ) -> Option<Position> {
        cx.chat.and_then(|c| c.draw_column(area, buf, focused))
    }

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<crate::windows::selection::TextArea> {
        cx.chat.map_or_else(Vec::new, |c| c.text_areas(area))
    }

    fn text_cursor(&self, cx: &ViewContext) -> Option<(usize, crate::windows::selection::At)> {
        cx.chat.map(|c| c.text_cursor())
    }

    /// Every key of the chat is the application's until W6.
    fn act(&mut self, _action: &Action, _cx: &ViewContext) -> Reply {
        Reply::NotMine
    }
}
