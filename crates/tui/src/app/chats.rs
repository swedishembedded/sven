// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for supervising parallel
// autonomous agents for its clients. If your team needs expertise in
// terminal interfaces for agent runtimes then you can procure our services
// by sending an email to info@swedishembedded.com.
//! Chats side by side (SL-SPEC-012 ARC-6 to ARC-8, OPEN-7): each chat pane
//! shows a conversation of its own. The conversation in use, whose
//! transcript, draft, queue and edit are live, is the one of the chat pane
//! in focus, or of the chat pane that had focus last when another view has
//! it (the source pane); the others keep theirs in their session entries
//! and are drawn from there. Keys, voice and what is pasted go to the
//! conversation in use, so to the chat pane in focus (ARC-8).

use ratatui::{buffer::Buffer, layout::Rect, style::Style, text::Line, widgets::Widget};
use sven_session_store::SessionId;

use crate::app::App;
use crate::windows::tab::Placement;
use crate::windows::view::Title;
use crate::windows::PaneId;

impl App {
    /// Whether pane `id` of the shown tab holds a chat.
    fn is_chat(&self, id: PaneId) -> bool {
        self.tab.pane(id).is_some_and(|p| p.view.name() == "chat")
    }

    /// The conversation chat pane `id` shows: its own, or the one in use.
    pub(crate) fn chat_conversation(&self, id: PaneId) -> SessionId {
        self.tab
            .pane(id)
            .and_then(|p| p.view.conversation().cloned())
            .unwrap_or_else(|| self.sessions.active_id.clone())
    }

    /// Every chat pane, in every tab, that keeps no conversation of its own
    /// keeps the one in use from now on: done before another conversation
    /// is put in use, so those panes go on showing theirs.
    fn bind_followers(&mut self) {
        let active = self.sessions.active_id.clone();
        let bind = |tab: &mut crate::windows::tab::Tab| {
            for id in tab.order() {
                if let Some(pane) = tab.pane_mut(id) {
                    if pane.view.name() == "chat" && pane.view.conversation().is_none() {
                        pane.view.keep_conversation(active.clone());
                    }
                }
            }
        };
        bind(&mut self.tab);
        self.tabs.each_hidden(bind);
    }

    /// The conversation put in use by a command (a new conversation, a
    /// resumed one, an agent's session) is the source pane's (ARC-6).
    pub(crate) fn source_chat_shows_active(&mut self) {
        let active = self.sessions.active_id.clone();
        let Some(id) = self.tab.find("chat") else {
            return;
        };
        if let Some(pane) = self.tab.pane_mut(id) {
            if pane.view.conversation().is_some_and(|c| *c != active) {
                pane.view.keep_conversation(active);
            }
        }
    }

    /// Whether a chat pane of any tab keeps `id` as its own: its state must
    /// stay in memory, to be drawn.
    pub(crate) fn kept_by_a_pane(&self, id: &SessionId) -> bool {
        let keeps = |tab: &crate::windows::tab::Tab| {
            tab.order()
                .into_iter()
                .any(|p| tab.pane(p).and_then(|p| p.view.conversation()) == Some(id))
        };
        keeps(&self.tab) || self.tabs.any_hidden(keeps)
    }

    /// After focus moved: the conversation of the chat pane in focus is put
    /// in use (ARC-6). Focus on another view keeps the one in use.
    pub(crate) async fn follow_chat_focus(&mut self) {
        let id = self.focused_pane();
        if !self.is_chat(id) {
            return;
        }
        let conversation = self.chat_conversation(id);
        if conversation == self.sessions.active_id
            || !self.sessions.entries.contains_key(&conversation)
        {
            return;
        }
        self.bind_followers();
        // In use, it is drawn from its own state from now on.
        self.chat_previews.remove(&conversation);
        self.switch_session(conversation).await;
    }

    /// `Enter` in the library (OPEN-7): the conversation in a new chat pane
    /// beside the pane in focus, with focus; a chat pane of the tab that
    /// shows it already gets focus instead.
    pub(crate) async fn open_conversation_beside(&mut self, conversation: SessionId) {
        let shown = self
            .tab
            .order()
            .into_iter()
            .find(|id| self.is_chat(*id) && self.chat_conversation(*id) == conversation);
        if let Some(id) = shown {
            self.tab.set_focus(id);
        } else {
            self.bind_followers();
            self.place(
                crate::views::chat::ChatView::of(conversation),
                Placement::Auto,
                50,
            );
        }
        self.follow_chat_focus().await;
    }

    /// `e` in the library (OPEN-7): the conversation in the chat pane the
    /// person came from, or in the source pane when another view had focus.
    pub(crate) async fn show_conversation_here(&mut self, conversation: SessionId) {
        let target = self.tab.find("chat");
        self.bind_followers();
        match target.and_then(|id| self.tab.pane_mut(id).map(|p| (id, p))) {
            Some((id, pane)) => {
                pane.view.keep_conversation(conversation);
                self.tab.set_focus(id);
                self.follow_chat_focus().await;
            }
            None => self.switch_session(conversation).await,
        }
    }

    /// The title of a chat pane that keeps a conversation not in use.
    pub(crate) fn other_chat_title(&self, conversation: &SessionId) -> Title {
        let entry = self.sessions.get(conversation);
        Title {
            name: "Chat".into(),
            state: entry.map(|e| e.title.clone()).unwrap_or_default(),
            lit: false,
        }
    }

    /// Draws a chat pane that keeps a conversation not in use (ARC-6): the
    /// end of its transcript, and under a rule its draft, as they were when
    /// it was last in use. Focus on the pane puts it in use.
    pub(crate) fn draw_other_chat(&self, conversation: &SessionId, area: Rect, buf: &mut Buffer) {
        let dim = Style::default().fg(crate::theme::TEXT_DIM);
        let entry = self.sessions.get(conversation);
        let Some(chat) = entry
            .and_then(|e| e.stored_chat.as_ref())
            .or_else(|| self.chat_previews.get(conversation))
        else {
            ratatui::widgets::Paragraph::new(Line::styled(
                "This conversation shows when its pane has focus.",
                dim,
            ))
            .render(area, buf);
            return;
        };
        let input_rows = area.height.min(2);
        let transcript = Rect {
            height: area.height - input_rows,
            ..area
        };
        let lines = self.transcript_of(chat, transcript.width.saturating_sub(1).max(1));
        let first = lines.len().saturating_sub(usize::from(transcript.height));
        ratatui::widgets::Paragraph::new(lines[first..].to_vec()).render(transcript, buf);
        if input_rows == 2 {
            let rule = Rect {
                y: transcript.bottom(),
                height: 1,
                ..area
            };
            let rule_char = if self.ascii() { "-" } else { "─" };
            buf.set_string(
                rule.x,
                rule.y,
                rule_char.repeat(usize::from(rule.width)),
                dim,
            );
            let draft = entry
                .and_then(|e| e.stored_input_buffer.clone())
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| "focus this pane to write".into());
            let cut = crate::width_utils::cut_end(
                &draft,
                usize::from(area.width.saturating_sub(2)),
                self.ascii(),
            );
            buf.set_string(area.x, rule.y + 1, format!("› {cut}"), dim);
        }
    }
}
