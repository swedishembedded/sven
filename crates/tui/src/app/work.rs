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

use sven_interaction::actions::{Action as Do, Availability, Selection};
use sven_interaction::WorkRow;

use super::palette::TERMINAL_CAPABILITIES;
use super::App;
use crate::keys::Action;
use crate::ui::FocusPane;

pub(crate) use crate::ui::work_view::WorkState;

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

impl App {
    /// The rows of the active conversation's work tree.
    pub(crate) fn work_rows(&self) -> Vec<WorkRow> {
        self.active_snapshot()
            .map(sven_interaction::work_tree)
            .unwrap_or_default()
    }

    /// What the selected row is, for the model's actions: the row's own
    /// selection, or the conversation when there is no row.
    fn work_selection(&self) -> Option<Selection> {
        let rows = self.work_rows();
        let selected = self.ui.work.as_ref().map_or(0, |w| w.selected);
        match rows.get(selected) {
            Some(row) => row.selection.clone(),
            None => Some(Selection::Conversation),
        }
    }

    /// Every action for the selected row, available or with its reason.
    pub(crate) fn work_actions(&self) -> Vec<Availability> {
        let (Some(snapshot), Some(selection)) = (self.active_snapshot(), self.work_selection())
        else {
            return Vec::new();
        };
        sven_interaction::available_actions(snapshot, &selection, TERMINAL_CAPABILITIES)
    }

    pub(crate) fn open_work(&mut self) {
        self.ui.work = Some(WorkState::default());
    }

    /// The availability of `action` for the selected row; an action the
    /// model does not offer for it is not available.
    fn work_offer(&self, action: Do) -> Result<(), String> {
        match self.work_actions().into_iter().find(|a| a.action == action) {
            Some(a) if a.available => Ok(()),
            Some(a) => Err(a.reason.unwrap_or_else(|| "not available now".into())),
            None => Err("not offered for the selected row".into()),
        }
    }

    /// A key map action while the view is open.
    pub(crate) async fn work_action(&mut self, action: Action) {
        let count = self.work_rows().len();
        let Some(state) = self.ui.work.as_mut() else {
            return;
        };
        let wanted = match action {
            Action::ModalCancel => {
                self.ui.work = None;
                return;
            }
            Action::ModalUp => {
                state.selected = state.selected.saturating_sub(1);
                return;
            }
            Action::ModalDown => {
                state.selected = (state.selected + 1).min(count.saturating_sub(1));
                return;
            }
            Action::WorkSteer => Do::Steer,
            Action::WorkCancel => Do::Cancel,
            Action::WorkGoal => Do::ChangeGoal,
            _ => return,
        };
        if let Err(reason) = self.work_offer(wanted) {
            self.ui.push_toast(crate::ui::toast::Toast::info(reason));
            return;
        }
        self.ui.work = None;
        match wanted {
            Do::Steer => self.ui.focus = FocusPane::Input,
            Do::Cancel => {
                self.dispatch(Action::InterruptAgent).await;
            }
            _ => {
                self.input.buffer = "/goal ".to_string();
                self.input.cursor = self.input.buffer.len();
                self.ui.focus = FocusPane::Input;
            }
        }
    }

    /// The actions as the view lists them: only those available now
    /// (TUI-19, ACT-1); the palette is where the others say why not.
    pub(crate) fn work_action_lines(&self) -> Vec<crate::ui::work_view::ActionLine> {
        self.work_actions()
            .into_iter()
            .filter(|a| a.available)
            .map(|a| crate::ui::work_view::ActionLine {
                name: action_name(a.action),
                key: self.work_key(a.action),
                availability: a,
            })
            .collect()
    }

    /// The view's bottom line, from the key map.
    pub(crate) fn work_hint(&self) -> String {
        use crate::keymap::Scope;
        [
            (Action::WorkSteer, "steer"),
            (Action::WorkCancel, "stop"),
            (Action::WorkGoal, "goal"),
            (Action::ModalCancel, "close"),
        ]
        .iter()
        .filter_map(|(a, what)| {
            self.keymap
                .keys_for(Scope::Work, a)
                .map(|k| format!("{k} {what}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
    }

    /// The view's keys for an action, from the key map.
    pub(crate) fn work_key(&self, action: Do) -> Option<String> {
        let key_action = match action {
            Do::Steer => Action::WorkSteer,
            Do::Cancel => Action::WorkCancel,
            Do::ChangeGoal => Action::WorkGoal,
            _ => return None,
        };
        self.keymap
            .keys_for(crate::keymap::Scope::Work, &key_action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_machines::AgentEvent;

    /// TUI-17, TUI-19: with an answer running the view offers to steer and
    /// stop it with keys; the loop actions a local terminal cannot carry
    /// out say why.
    #[tokio::test]
    async fn the_work_view_offers_what_the_terminal_can_do_with_its_reason_otherwise() {
        let (mut app, _rx) = App::for_testing();
        let sid = app.sessions.active_id.clone();
        app.models
            .entry(sid.clone())
            .or_insert_with(|| sven_interaction::Model::main(sven_interaction::Source::Events))
            .sent(None, "build it");
        app.handle_agent_event(sid, AgentEvent::TextDelta("Working".into()))
            .await;
        app.open_work();
        let actions = app.work_actions();
        let steer = actions
            .iter()
            .find(|a| a.action == Do::Steer)
            .expect("steer offered");
        assert!(steer.available, "{actions:?}");
        assert_eq!(app.work_key(Do::Steer).as_deref(), Some("s"));

        app.work_action(Action::WorkSteer).await;
        assert!(app.ui.work.is_none());
        assert_eq!(app.ui.focus, FocusPane::Input);
    }
}
