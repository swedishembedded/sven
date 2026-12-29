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

use super::{work_loop, TERMINAL_CAPABILITIES};
use sven_interaction::LoopPane;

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
        Do::Start | Do::Pause | Do::Resume => Some(Action::WorkPlay),
        Do::Retry | Do::ResolveRedo => Some(Action::WorkRetry),
        Do::ResolveDone => Some(Action::WorkDone),
        Do::ResolveSkip => Some(Action::WorkSkip),
        Do::Rerun => Some(Action::WorkRerun),
        Do::KeepStale => Some(Action::WorkKeep),
        Do::StopStep => Some(Action::WorkStopStep),
        Do::ChangePlan => Some(Action::WorkEdit),
        Do::Save => Some(Action::WorkSave),
        Do::Close => Some(Action::WorkClose),
        _ => None,
    }
}

const HINTS: &[(Action, &str)] = &[
    (Action::WorkPlay, "play/pause"),
    (Action::WorkRetry, "try again"),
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

    /// The conversation's loop as the interaction model's pane says it; none
    /// when the conversation holds no plan (then the tree of runs shows).
    fn pane(cx: &ViewContext) -> Option<LoopPane> {
        cx.snapshot
            .and_then(|s| sven_interaction::loop_pane(s, TERMINAL_CAPABILITIES))
    }

    /// The part of the view's area under the loop's header and values lines.
    fn under_header(area: Rect) -> Rect {
        let head = if area.height >= 6 { 2 } else { 0 };
        Rect::new(area.x, area.y + head, area.width, area.height - head)
    }

    /// What a key asks of the loop, with the pane in hand.
    fn loop_act(&mut self, action: &Action, pane: &LoopPane, cx: &ViewContext) -> Reply {
        let flat = work_loop::flat(pane);
        let row = flat.get(self.selected).map(|(_, row)| *row);
        let toast = |why: String| Reply::effect(Effect::Toast(why));
        let command = |c: sven_frontend::LoopAction| Reply::effect(Effect::Loop(c));
        // A command on the selected step, when the step offers it.
        let on_row = |wanted: Do| -> Reply {
            let Some(row) = row else {
                return toast("select a step first".into());
            };
            if let Err(why) = work_loop::offered(row, wanted) {
                return toast(why);
            }
            match work_loop::command(wanted, row) {
                Some(c) => command(c),
                None => Reply::took(),
            }
        };
        match action {
            Action::WorkPlay => {
                let main = &pane.header.main;
                if !main.available {
                    return toast(main.reason.clone().unwrap_or_else(|| "not available now".into()));
                }
                match work_loop::main_command(main.action) {
                    Some(c) => command(c),
                    None => Reply::took(),
                }
            }
            Action::WorkRetry => on_row(Do::Retry),
            Action::WorkDone => on_row(Do::ResolveDone),
            Action::WorkSkip => on_row(Do::ResolveSkip),
            Action::WorkRerun => on_row(Do::Rerun),
            Action::WorkKeep => on_row(Do::KeepStale),
            Action::WorkStopStep => on_row(Do::StopStep),
            Action::WorkEdit => match row {
                Some(row) => Reply::Took(vec![
                    Effect::Close,
                    Effect::Write(Some(format!("Change step {}: ", row.name))),
                ]),
                None => toast("select a step first".into()),
            },
            Action::WorkSave => command(work_loop::save(false)),
            Action::WorkSaveTemplate => command(work_loop::save(true)),
            Action::WorkMakeGeneric => Reply::Took(vec![
                Effect::Close,
                Effect::Write(Some(
                    "Make the loop generic: no literal values in its steps, only fields. Then save it as a template."
                        .into(),
                )),
            ]),
            Action::WorkClose => command(sven_frontend::LoopAction::Close),
            Action::WorkCopyYaml => match cx.snapshot.map(sven_interaction::loop_yaml) {
                Some(Ok(text)) => Reply::effect(Effect::Copy {
                    text,
                    what: "the loop as YAML",
                }),
                Some(Err(why)) => toast(why),
                None => Reply::took(),
            },
            _ => Reply::NotMine,
        }
    }

    /// Draws the loop: the header line, the line of values, the steps with
    /// their states, and what can be done to the selected step (TRM-1).
    fn draw_loop(&mut self, area: Rect, buf: &mut Buffer, cx: &ViewContext, pane: &LoopPane) {
        use ratatui::style::{Modifier, Style};
        use ratatui::text::Line;
        use ratatui::widgets::Paragraph;

        let flat = work_loop::flat(pane);
        self.selected = self.selected.min(flat.len().saturating_sub(1));
        if area.height >= 6 {
            let width = usize::from(area.width);
            let head = crate::width_utils::cut_label(&work_loop::header(pane), width, cx.ascii);
            let values = crate::width_utils::cut_label(&work_loop::values(pane), width, cx.ascii);
            Paragraph::new(vec![
                Line::styled(
                    head,
                    Style::default()
                        .fg(crate::theme::BAR_AGENT)
                        .add_modifier(Modifier::BOLD),
                ),
                Line::styled(values, Style::default().fg(crate::theme::TEXT_DIM)),
            ])
            .render(Rect::new(area.x, area.y, area.width, 2), buf);
        }
        let mut actions: Vec<ActionLine> = Vec::new();
        let mut line = |availability: Availability, name: &str, key: Option<Action>| {
            actions.push(ActionLine {
                name: name.to_string(),
                key: key.and_then(|k| cx.key(Scope::Work, &k)),
                availability,
            });
        };
        if let Some((_, row)) = flat.get(self.selected) {
            for a in &row.actions {
                line(
                    a.clone(),
                    work_loop::action_words(a.action),
                    key_action(a.action),
                );
            }
        }
        let main = &pane.header.main;
        line(
            Availability {
                action: main.action,
                available: main.available,
                reason: main.reason.clone(),
            },
            &main.label.to_lowercase(),
            Some(Action::WorkPlay),
        );
        let always = |action: Do| Availability {
            action,
            available: true,
            reason: None,
        };
        line(always(Do::Open), "copy as YAML", Some(Action::WorkCopyYaml));
        line(always(Do::Save), "save as a loop", Some(Action::WorkSave));
        line(
            always(Do::Save),
            "save as a template",
            Some(Action::WorkSaveTemplate),
        );
        line(
            always(Do::Open),
            "make generic: ask sven to remove literals",
            Some(Action::WorkMakeGeneric),
        );
        for a in &pane.menu {
            if a.action != Do::Save {
                line(
                    a.clone(),
                    work_loop::action_words(a.action),
                    key_action(a.action),
                );
            }
        }
        let rows = work_loop::view_rows(pane);
        Tree {
            ascii: cx.ascii,
            rows: &rows,
            selected: self.selected,
            actions: &actions,
        }
        .render(Self::under_header(area), buf);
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
        let rows: Vec<crate::ui::work_view::ViewRow> = match Self::pane(cx) {
            Some(pane) => work_loop::view_rows(&pane),
            None => Self::rows(cx).into_iter().map(Into::into).collect(),
        };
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
        if Self::pane(cx).is_some() {
            return None;
        }
        Self::rows(cx).get(self.selected)?.selection.clone()
    }

    /// The cursor goes to the selected run, step or item; for a tool call,
    /// to the step it was made in (SEL-3).
    fn follow(&mut self, subject: &sven_interaction::actions::Selection, cx: &ViewContext) {
        use sven_interaction::actions::Selection;
        if Self::pane(cx).is_some() {
            return;
        }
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
        if let Some(pane) = Self::pane(cx) {
            return work_loop::view_rows(&pane)
                .iter()
                .any(|r| r.state == "needs you");
        }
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
        (Self::pane(cx).is_none() && Self::rows(cx).is_empty()).then(|| Placeholder {
            stand: Stand::Empty,
            what: "Runs, loops and agents of this conversation show here.".into(),
            next: Some(Next::Do {
                words: "Ask sven to make a plan, or type `/loop`".into(),
                action: Action::OpenPalette,
                scope: Scope::Global,
            }),
        })
    }

    fn text_areas(&self, area: Rect, cx: &ViewContext) -> Vec<crate::windows::selection::TextArea> {
        if let Some(pane) = Self::pane(cx) {
            let rows = work_loop::view_rows(&pane);
            return crate::ui::work_view::tree_text(
                Self::under_header(area),
                &rows,
                self.selected,
                cx.ascii,
            )
            .into_iter()
            .collect();
        }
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
        if let Some(pane) = Self::pane(cx) {
            self.draw_loop(area, buf, cx, &pane);
            return None;
        }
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
        if let Some(pane) = Self::pane(cx) {
            let count = work_loop::flat(&pane).len();
            match action {
                Action::ModalUp => {
                    self.selected = self.selected.saturating_sub(1);
                    return Reply::took();
                }
                Action::ModalDown => {
                    self.selected = (self.selected + 1).min(count.saturating_sub(1));
                    return Reply::took();
                }
                _ => match self.loop_act(action, &pane, cx) {
                    Reply::NotMine => {}
                    reply => return reply,
                },
            }
        }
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

    /// A model of a conversation whose host told it a plan of two steps.
    fn model_with_plan() -> sven_interaction::Model {
        let fact: sven_vocab::loop_plan::LoopFact = serde_json::from_value(serde_json::json!({
            "fact": "revision",
            "loop_id": "l",
            "revision": 1,
            "digest": "d",
            "by": "person",
            "outline": {
                "name": "refactor",
                "steps": [
                    {"name": "list", "title": "List the files", "kind": "message"},
                    {"name": "each", "title": "Change each file", "kind": "message"}
                ]
            }
        }))
        .unwrap();
        let mut model = sven_interaction::Model::main(sven_interaction::Source::Events);
        model.apply_frames(&[sven_interaction::Frame::unstamped(
            None,
            sven_machines::AgentEvent::LoopFact(fact),
        )]);
        model
    }

    /// TRM-1, TRM-4: a plan the host told draws its header and its steps in
    /// the work view, and one key plays it, with the command the model says.
    #[test]
    fn a_ready_loop_is_drawn_with_its_header_and_played_with_one_key() {
        let context = Context::of(model_with_plan());
        context.with(|cx| {
            let mut view = WorkView::default();
            let area = Rect::new(0, 0, 80, 14);
            let mut buf = Buffer::empty(area);
            view.draw(area, &mut buf, cx, true);
            let text: String = (0..area.height)
                .flat_map(|y| (0..area.width).map(move |x| (x, y)))
                .map(|(x, y)| buf[(x, y)].symbol().to_string())
                .collect();
            assert!(text.contains("refactor"), "{text}");
            assert!(text.contains("ready"), "{text}");
            assert!(text.contains("List the files"), "{text}");
            assert_eq!(
                view.act(&Action::WorkPlay, cx),
                Reply::effect(Effect::Loop(sven_frontend::LoopAction::Start {
                    revision: String::new(),
                    digest: None,
                    inputs: serde_json::json!({}),
                    thread: "main".into(),
                }))
            );
        });
    }

    /// TRM-4: an action the step does not offer says why and sends nothing.
    #[test]
    fn a_step_that_has_not_started_cannot_be_marked_done() {
        let context = Context::of(model_with_plan());
        context.with(|cx| {
            let mut view = WorkView::default();
            assert!(matches!(
                view.act(&Action::WorkDone, cx),
                Reply::Took(effects) if matches!(effects.as_slice(), [Effect::Toast(_)])
            ));
        });
    }

    /// SAV-6: the key that copies the loop copies the model's document text.
    #[test]
    fn copy_as_yaml_asks_the_interaction_model_for_the_text() {
        let context = Context::of(model_with_plan());
        context.with(|cx| {
            let mut view = WorkView::default();
            // The plan told here carries no text, so the model says why not.
            assert!(matches!(
                view.act(&Action::WorkCopyYaml, cx),
                Reply::Took(effects) if matches!(effects.as_slice(), [Effect::Toast(_)])
            ));
        });
    }
}
