// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements oversight of autonomous agent work for its
// clients. If your team needs expertise in agent loops people can steer then
// you can procure our services by sending an email to
// info@swedishembedded.com.
//! The work view (SL-SPEC-004 TUI-17 to TUI-19): the conversation's work as
//! a tree (`sven_interaction::work_tree`), drawn live from the model, the
//! selected row's details, and what the person can do to it: each action
//! the model offers with its key, or the reason it is not available here.

use ratatui::{
    buffer::Buffer,
    layout::{Position, Rect},
    widgets::Widget,
};
use sven_interaction::actions::{Action as Do, Availability, Selection};
use sven_interaction::WorkRow;

use crate::keymap::Scope;
use crate::keys::Action;
use crate::ui::work_view::{ActionLine, WorkView as Tree};
use crate::windows::view::{Effect, Next, Placeholder, Reply, Stand, Title, View, ViewContext};

use super::TERMINAL_CAPABILITIES;

/// An action's name in words: `ChangeGoal` as `change goal`.
pub(crate) fn action_name(action: Do) -> String {
    let mut name = String::new();
    for (i, c) in format!("{action:?}").chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            name.push(' ');
        }
        name.push(c.to_ascii_lowercase());
    }
    name
}

/// The key map action of a work action the view carries out.
fn key_action(action: Do) -> Option<Action> {
    match action {
        Do::Steer => Some(Action::WorkSteer),
        Do::Cancel => Some(Action::WorkCancel),
        Do::ChangeGoal => Some(Action::WorkGoal),
        _ => None,
    }
}

const HINTS: &[(Action, &str)] = &[
    (Action::WorkSteer, "steer"),
    (Action::WorkOpenAgent, "agent's session"),
    (Action::WorkCancel, "stop"),
    (Action::WorkGoal, "goal"),
    (Action::ModalCancel, "close"),
];

/// The work view: its own selection; the rows are read from the model, so
/// the tree is always current.
#[derive(Debug, Default)]
pub(crate) struct WorkView {
    selected: usize,
}

impl WorkView {
    pub(crate) fn boxed() -> Box<dyn View> {
        Box::new(Self::default())
    }

    fn rows(cx: &ViewContext) -> Vec<WorkRow> {
        cx.snapshot
            .map(sven_interaction::work_tree)
            .unwrap_or_default()
    }

    /// Every action for the selected row, available or with its reason:
    /// the row's own selection, or the conversation when there is no row.
    fn actions(&self, cx: &ViewContext) -> Vec<Availability> {
        let Some(snapshot) = cx.snapshot else {
            return Vec::new();
        };
        let selection = match Self::rows(cx).get(self.selected) {
            Some(row) => row.selection.clone(),
            None => Some(Selection::Conversation),
        };
        let Some(selection) = selection else {
            return Vec::new();
        };
        sven_interaction::available_actions(snapshot, &selection, TERMINAL_CAPABILITIES)
    }

    /// The availability of `action` for the selected row; an action the
    /// model does not offer for it is not available.
    fn offer(&self, cx: &ViewContext, action: Do) -> Result<(), String> {
        match self.actions(cx).into_iter().find(|a| a.action == action) {
            Some(a) if a.available => Ok(()),
            Some(a) => Err(a.reason.unwrap_or_else(|| "not available now".into())),
            None => Err("not offered for the selected row".into()),
        }
    }
}

impl View for WorkView {
    fn name(&self) -> &'static str {
        "work"
    }

    fn title(&self, cx: &ViewContext) -> Title {
        let rows: Vec<crate::ui::work_view::ViewRow> =
            Self::rows(cx).into_iter().map(Into::into).collect();
        Title {
            name: "work".into(),
            state: crate::ui::work_view::waiting_words(&rows),
            lit: false,
        }
    }

    /// The row's name, and its session for an agent (MNU-6).
    fn menu(
        &self,
        _at: Option<Position>,
        _area: Rect,
        cx: &ViewContext,
    ) -> Vec<crate::windows::menu::MenuEntry> {
        use crate::windows::menu::MenuEntry;
        let Some(row) = Self::rows(cx).into_iter().nth(self.selected) else {
            return Vec::new();
        };
        let mut entries = vec![MenuEntry::copy("Copy the name", row.label, "the name")];
        if row.agent.is_some() {
            entries.push(MenuEntry::action("Open its session", Action::WorkOpenAgent));
        }
        entries
    }

    fn selection(&self, cx: &ViewContext) -> Option<sven_interaction::actions::Selection> {
        Self::rows(cx).get(self.selected)?.selection.clone()
    }

    /// The cursor goes to the selected run, step or item; for a tool call,
    /// to the step it was made in (SEL-3).
    fn follow(&mut self, subject: &sven_interaction::actions::Selection, cx: &ViewContext) {
        use sven_interaction::actions::Selection;
        let rows = Self::rows(cx);
        let exact = rows
            .iter()
            .position(|r| r.selection.as_ref() == Some(subject));
        let by_call = || {
            let (Selection::Tool { call_id }, Some(snapshot)) = (subject, cx.snapshot) else {
                return None;
            };
            rows.iter().position(|r| {
                matches!(&r.selection, Some(step @ Selection::Step { .. })
                    if snapshot.calls_of(step).contains(call_id))
            })
        };
        if let Some(at) = exact.or_else(by_call) {
            self.selected = at;
        }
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
        Self::rows(cx).iter().any(|r| r.state == "needs you")
    }

    fn min_size(&self) -> (u16, u16) {
        (28, 4)
    }

    fn scope(&self) -> Scope {
        Scope::Work
    }

    fn hints(&self) -> &'static [(Action, &'static str)] {
        HINTS
    }

    fn placeholder(&self, cx: &ViewContext) -> Option<Placeholder> {
        Self::rows(cx).is_empty().then(|| Placeholder {
            stand: Stand::Empty,
            what: "Runs, loops and agents of this conversation show here.".into(),
            next: Some(Next::Do {
                words: "Ask the agent to start one, or start a loop".into(),
                action: Action::OpenPalette,
                scope: Scope::Global,
            }),
        })
    }

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<crate::windows::selection::TextArea> {
        let rows: Vec<_> = Self::rows(cx).into_iter().map(Into::into).collect();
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
        let rows: Vec<_> = Self::rows(cx).into_iter().map(Into::into).collect();
        // The actions as the view lists them: only those available now
        // (TUI-19, ACT-1); the palette is where the others say why not.
        let actions: Vec<ActionLine> = self
            .actions(cx)
            .into_iter()
            .filter(|a| a.available)
            .map(|a| ActionLine {
                name: action_name(a.action),
                key: key_action(a.action).and_then(|k| cx.key(Scope::Work, &k)),
                availability: a,
            })
            .collect();
        Tree {
            ascii: cx.ascii,
            rows: &rows,
            selected: self.selected,
            actions: &actions,
        }
        .render(area, buf);
        None
    }

    fn act(&mut self, action: &Action, cx: &ViewContext) -> Reply {
        let wanted = match action {
            Action::ModalCancel => return Reply::effect(Effect::Close),
            Action::ModalUp => {
                self.selected = self.selected.saturating_sub(1);
                return Reply::took();
            }
            Action::ModalDown => {
                let count = Self::rows(cx).len();
                self.selected = (self.selected + 1).min(count.saturating_sub(1));
                return Reply::took();
            }
            Action::WorkOpenAgent => {
                return match Self::rows(cx)
                    .get(self.selected)
                    .and_then(|r| r.agent.clone())
                {
                    Some(handle) => Reply::effect(Effect::ShowAgent(handle)),
                    None => Reply::took(),
                };
            }
            Action::WorkSteer => Do::Steer,
            Action::WorkCancel => Do::Cancel,
            Action::WorkGoal => Do::ChangeGoal,
            _ => return Reply::took(),
        };
        if let Err(reason) = self.offer(cx, wanted) {
            return Reply::effect(Effect::Toast(reason));
        }
        let then = match wanted {
            Do::Steer => Effect::Write(None),
            Do::Cancel => Effect::Do(Action::InterruptAgent),
            _ => Effect::Write(Some("/goal ".into())),
        };
        Reply::Took(vec![Effect::Close, then])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::testing::Context;

    /// TUI-17, TUI-19: with an answer running the view offers to steer and
    /// stop it with keys; the loop actions a local terminal cannot carry
    /// out say why.
    #[test]
    fn the_work_view_offers_what_the_terminal_can_do_with_its_reason_otherwise() {
        let mut model = sven_interaction::Model::main(sven_interaction::Source::Events);
        model.sent(None, "build it");
        model.apply_frames(&[sven_interaction::Frame::unstamped(
            None,
            sven_machines::AgentEvent::TextDelta("Working".into()),
        )]);
        let context = Context::of(model);
        context.with(|cx| {
            let mut view = WorkView::default();
            let steer = view
                .actions(cx)
                .into_iter()
                .find(|a| a.action == Do::Steer)
                .expect("steer offered");
            assert!(steer.available);
            assert_eq!(
                cx.key(Scope::Work, &Action::WorkSteer).as_deref(),
                Some("s")
            );
            assert_eq!(
                view.act(&Action::WorkSteer, cx),
                Reply::Took(vec![Effect::Close, Effect::Write(None)])
            );
            assert_eq!(
                view.act(&Action::ModalCancel, cx),
                Reply::effect(Effect::Close)
            );
        });
    }
}
