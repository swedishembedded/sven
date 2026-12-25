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

use sven_interaction::actions::Selection;
use sven_session_store::SessionId;

use super::palette::TERMINAL_CAPABILITIES;
use super::App;
use crate::keys::Action;
use crate::ui::work_view::{ActionLine, ViewRow};

/// The view while it is open: only the selection, the rows are read from
/// the models at each frame.
#[derive(Debug, Clone, Default)]
pub(crate) struct AttentionState {
    pub selected: usize,
}

/// A row with the conversation it belongs to and, for an item, its id.
pub(crate) struct AttentionRow {
    pub row: ViewRow,
    pub session: SessionId,
    pub item: Option<String>,
}

impl App {
    /// Every open conversation with something waiting, in the sidebar's
    /// order, each followed by its items.
    pub(crate) fn attention_rows(&self) -> Vec<AttentionRow> {
        let mut out = Vec::new();
        for id in &self.sessions.display_order {
            let Some(snapshot) = self.models.get(id).map(sven_interaction::Model::snapshot) else {
                continue;
            };
            if snapshot.attention.is_empty() {
                continue;
            }
            let title = self
                .sessions
                .get(id)
                .map_or_else(|| id.as_str().to_string(), |e| e.title.clone());
            out.push(AttentionRow {
                row: ViewRow {
                    depth: 0,
                    label: title,
                    state: format!("{} waiting", snapshot.attention.len()),
                    progress: None,
                    detail: Vec::new(),
                },
                session: id.clone(),
                item: None,
            });
            for item in &snapshot.attention {
                let (label, detail) = sven_interaction::attention_detail(item);
                out.push(AttentionRow {
                    row: ViewRow {
                        depth: 1,
                        label,
                        state: "needs you".into(),
                        progress: None,
                        detail,
                    },
                    session: id.clone(),
                    item: Some(item.id()),
                });
            }
        }
        out
    }

    pub(crate) fn open_attention(&mut self) {
        self.ui.attention = Some(AttentionState::default());
    }

    /// The decisions for the selected item, available or with the reason.
    pub(crate) fn attention_action_lines(&self) -> Vec<ActionLine> {
        let selected = self.ui.attention.as_ref().map_or(0, |a| a.selected);
        let rows = self.attention_rows();
        let Some(AttentionRow {
            session,
            item: Some(id),
            ..
        }) = rows.get(selected)
        else {
            return Vec::new();
        };
        let Some(snapshot) = self
            .models
            .get(session)
            .map(sven_interaction::Model::snapshot)
        else {
            return Vec::new();
        };
        let selection = Selection::Attention { id: id.clone() };
        sven_interaction::available_actions(snapshot, &selection, TERMINAL_CAPABILITIES)
            .into_iter()
            .filter(|a| a.available)
            .map(|a| ActionLine {
                name: super::work::action_name(a.action),
                key: None,
                availability: a,
            })
            .collect()
    }

    pub(crate) fn attention_hint(&self) -> String {
        use crate::keymap::Scope;
        [
            (Action::AttentionGoTo, "go to it"),
            (Action::ModalCancel, "close"),
        ]
        .iter()
        .filter_map(|(a, what)| {
            self.keymap
                .keys_for(Scope::Attention, a)
                .map(|k| format!("{k} {what}"))
        })
        .collect::<Vec<_>>()
        .join("  ")
    }

    /// A key map action while the view is open.
    pub(crate) async fn attention_action(&mut self, action: Action) {
        let rows = self.attention_rows();
        let Some(state) = self.ui.attention.as_mut() else {
            return;
        };
        match action {
            Action::ModalCancel => self.ui.attention = None,
            Action::ModalUp => state.selected = state.selected.saturating_sub(1),
            Action::ModalDown => {
                state.selected = (state.selected + 1).min(rows.len().saturating_sub(1));
            }
            Action::AttentionGoTo => {
                if let Some(row) = rows.get(state.selected) {
                    let target = row.session.clone();
                    self.ui.attention = None;
                    if target != self.sessions.active_id {
                        self.switch_session(target).await;
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sven_machines::AgentEvent;

    /// TUI-23: a question waiting in the conversation is listed under it
    /// with what it asks, and the decision is offered.
    #[tokio::test]
    async fn the_attention_view_lists_what_waits_with_its_details() {
        let (mut app, _rx) = App::for_testing();
        let sid = app.sessions.active_id.clone();
        app.handle_agent_event(
            sid,
            AgentEvent::Question {
                id: "q1".into(),
                questions: vec!["Which port?".into()],
                link: None,
            },
        )
        .await;
        app.open_attention();
        let rows = app.attention_rows();
        assert_eq!(rows.len(), 2, "the conversation, then its item");
        assert_eq!(rows[1].row.label, "question");
        assert_eq!(rows[1].row.detail, ["Which port?"]);
        app.attention_action(Action::ModalDown).await;
        let names: Vec<String> = app
            .attention_action_lines()
            .into_iter()
            .filter(|a| a.availability.available)
            .map(|a| a.name)
            .collect();
        assert!(names.contains(&"answer".to_string()), "{names:?}");
    }
}
