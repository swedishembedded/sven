// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements oversight of autonomous agent work for its
// clients. If your team needs expertise in agent loops people can steer then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! The attention view (SL-SPEC-004 TUI-23): what waits for the person in
//! every open conversation, each conversation with its items under it, the
//! selected item's details (`sven_interaction::attention_detail`) and the
//! decisions the model offers for it, with the reason when the terminal
//! cannot make one. Enter goes to the item's conversation, where its
//! question or approval is answered.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};
use sven_interaction::actions::Selection;
use sven_session_store::SessionId;

use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::work_view::{ActionLine, ViewRow, WorkView as Tree};
use crate::windows::view::{Effect, Next, Placeholder, Reply, Stand, Title, View, ViewContext};

use super::work::action_name;
use super::TERMINAL_CAPABILITIES;

const HINTS: &[(Action, &str)] = &[
    (Action::AttentionGoTo, "go to it"),
    (Action::ModalCancel, "close"),
];

/// A row with the conversation it belongs to and, for an item, its id.
struct Row {
    row: ViewRow,
    session: SessionId,
    item: Option<String>,
}

/// Every open conversation with something waiting, in the library's order,
/// each followed by its items.
fn rows(cx: &ViewContext) -> Vec<Row> {
    let mut out = Vec::new();
    for conversation in cx.conversations {
        let snapshot = conversation.snapshot;
        if snapshot.attention.is_empty() {
            continue;
        }
        out.push(Row {
            row: ViewRow {
                depth: 0,
                label: conversation.title.to_string(),
                state: format!("{} waiting", snapshot.attention.len()),
                progress: None,
                detail: Vec::new(),
            },
            session: conversation.id.clone(),
            item: None,
        });
        for item in &snapshot.attention {
            let (label, detail) = sven_interaction::attention_detail(item);
            out.push(Row {
                row: ViewRow {
                    depth: 1,
                    label,
                    state: "needs you".into(),
                    progress: None,
                    detail,
                },
                session: conversation.id.clone(),
                item: Some(item.id()),
            });
        }
    }
    out
}

/// The attention view: only its selection; the rows are read from the
/// models at each frame.
#[derive(Debug, Default)]
pub(crate) struct AttentionView {
    selected: usize,
}

impl AttentionView {
    pub(crate) fn boxed() -> Box<dyn View> {
        Box::new(Self::default())
    }

    /// The decisions for the selected item that the terminal can make now.
    fn action_lines(&self, cx: &ViewContext, rows: &[Row]) -> Vec<ActionLine> {
        let Some(Row {
            session,
            item: Some(id),
            ..
        }) = rows.get(self.selected)
        else {
            return Vec::new();
        };
        let Some(conversation) = cx.conversations.iter().find(|c| c.id == session) else {
            return Vec::new();
        };
        let selection = Selection::Attention { id: id.clone() };
        sven_interaction::available_actions(
            conversation.snapshot,
            &selection,
            TERMINAL_CAPABILITIES,
        )
        .into_iter()
        .filter(|a| a.available)
        .map(|a| ActionLine {
            name: action_name(a.action),
            key: None,
            availability: a,
        })
        .collect()
    }
}

impl View for AttentionView {
    fn name(&self) -> &'static str {
        "attention"
    }

    fn title(&self, cx: &ViewContext) -> Title {
        let waiting: usize = cx
            .conversations
            .iter()
            .map(|c| c.snapshot.attention.len())
            .sum();
        Title {
            name: "attention".into(),
            state: match waiting {
                0 => String::new(),
                1 => "1 needs you".into(),
                n => format!("{n} need you"),
            },
            lit: false,
        }
    }

    /// An item of the subject's conversation (SEL-1).
    fn selection(&self, cx: &ViewContext) -> Option<sven_interaction::actions::Selection> {
        let rows = rows(cx);
        let row = rows.get(self.selected)?;
        if Some(&row.session) != cx.subject {
            return None;
        }
        row.item
            .clone()
            .map(|id| sven_interaction::actions::Selection::Attention { id })
    }

    /// The selected row (VIS-1).
    fn text_cursor(&self, _cx: &ViewContext) -> Option<(usize, crate::windows::selection::At)> {
        Some((
            0,
            crate::windows::selection::At {
                line: self.selected,
                column: 0,
            },
        ))
    }

    fn waits(&self, cx: &ViewContext) -> bool {
        !rows(cx).is_empty()
    }

    fn min_size(&self) -> (u16, u16) {
        (28, 3)
    }

    fn scope(&self) -> Scope {
        Scope::Attention
    }

    fn hints(&self) -> &'static [(Action, &'static str)] {
        HINTS
    }

    fn placeholder(&self, cx: &ViewContext) -> Option<Placeholder> {
        rows(cx).is_empty().then(|| Placeholder {
            stand: Stand::Empty,
            what: "Questions, reviews and gates that wait for you show here.".into(),
            next: Some(Next::Say("Nothing waits for you now.".into())),
        })
    }

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<crate::windows::selection::TextArea> {
        let rows: Vec<ViewRow> = rows(cx).into_iter().map(|r| r.row).collect();
        crate::ui::work_view::tree_text(area, &rows, self.selected, cx.ascii)
            .into_iter()
            .collect()
    }

    fn draw(
        &mut self,
        area: Rect,
        buf: &mut Buffer,
        cx: &ViewContext,
        _focused: bool,
    ) -> Option<Position> {
        let rows = rows(cx);
        let actions = self.action_lines(cx, &rows);
        let shown: Vec<ViewRow> = rows.into_iter().map(|r| r.row).collect();
        Tree {
            ascii: cx.ascii,
            rows: &shown,
            selected: self.selected,
            actions: &actions,
        }
        .render(area, buf);
        None
    }

    fn act(&mut self, action: &Action, cx: &ViewContext) -> Reply {
        match action {
            Action::ModalCancel => Reply::effect(Effect::Close),
            Action::ModalUp => {
                self.selected = self.selected.saturating_sub(1);
                Reply::took()
            }
            Action::ModalDown => {
                self.selected = (self.selected + 1).min(rows(cx).len().saturating_sub(1));
                Reply::took()
            }
            Action::AttentionGoTo => match rows(cx).get(self.selected) {
                Some(row) => Reply::Took(vec![
                    Effect::Close,
                    Effect::ShowConversation(row.session.clone()),
                ]),
                None => Reply::took(),
            },
            _ => Reply::took(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::testing::Context;

    /// TUI-23: a question waiting in the conversation is listed under it
    /// with what it asks, and the decision is offered.
    #[test]
    fn the_attention_view_lists_what_waits_with_its_details() {
        let mut model = sven_interaction::Model::main(sven_interaction::Source::Events);
        model.apply_frames(&[sven_interaction::Frame::unstamped(
            None,
            sven_machines::AgentEvent::Question {
                id: "q1".into(),
                questions: vec!["Which port?".into()],
                link: None,
            },
        )]);
        let context = Context::of(model);
        context.with(|cx| {
            let listed = rows(cx);
            assert_eq!(listed.len(), 2, "the conversation, then its item");
            assert_eq!(listed[1].row.label, "question");
            assert_eq!(listed[1].row.detail, ["Which port?"]);
            let mut view = AttentionView::default();
            view.act(&Action::ModalDown, cx);
            let names: Vec<String> = view
                .action_lines(cx, &listed)
                .into_iter()
                .map(|a| a.name)
                .collect();
            assert!(names.contains(&"answer".to_string()), "{names:?}");
            assert_eq!(
                view.act(&Action::AttentionGoTo, cx),
                Reply::Took(vec![
                    Effect::Close,
                    Effect::ShowConversation(context.id().clone())
                ])
            );
        });
    }
}
