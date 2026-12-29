// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The cards of a message (SL-SPEC-004 IM-9): what an agent asked a person,
//! a person decided, and how the goal stood, each a part of the answer it
//! happened in, at the place it happened. A decision updates the card that
//! asked, wherever it sits, so a surface draws one card with its state and
//! never joins two entries itself.

use sven_journal::{Body, ConnectorCall, DataSharing};

use super::parts::{first_entry, goal_view, shown};
use super::Model;
use crate::snapshot::{
    ApprovalState, GoalEvent, Message, MessageState, MoveInitiator, Part, QuestionState, Role,
};

impl Model {
    /// The card side of an entry: approvals, questions and goals. The rest
    /// of what the entry means (attention, the goal of the conversation) is
    /// the entry's own arm.
    pub(super) fn card_entry(&mut self, answer: Option<&str>, body: &Body) {
        match body {
            Body::ApprovalAsked {
                call_id,
                tool,
                capability,
            } => self.approval_asked(answer, call_id, tool, capability),
            Body::ApprovalDetails {
                call_id,
                connector,
                data_sharing,
            } => self.approval_details(answer, call_id, connector.as_ref(), data_sharing.as_ref()),
            Body::ApprovalAnswered {
                call_id,
                approved,
                by,
            } => self.approval_answered(answer, call_id, *approved, by.as_deref()),

            Body::QuestionAsked {
                id,
                questions,
                link,
            } => self.question_asked(answer, id, questions, link.as_deref()),
            Body::QuestionAnswered { id, answer: said } => {
                self.question_answered(answer, id, &shown(said));
            }
            Body::GoalSet { goal } => {
                self.goal_card(
                    answer,
                    GoalEvent::Set,
                    Some(goal_view(goal, None, false)),
                    "",
                );
            }
            Body::GoalChanged { goal, note } => {
                let view = goal_view(goal, None, false);
                self.goal_card(answer, GoalEvent::Changed, Some(view), note);
            }
            Body::GoalCleared { note, .. } => {
                self.goal_card(answer, GoalEvent::Cleared, None, note)
            }
            // The goal of a loop step is the step's, not a card.
            Body::GoalMet {
                goal,
                by,
                run: None,
                step: None,
            } => {
                let view = goal_view(goal, by.clone(), by.is_some());
                self.goal_card(answer, GoalEvent::Met, Some(view), "");
            }
            Body::GoalGivenUp { goal, reason } => {
                let view = goal_view(goal, None, false);
                self.goal_card(answer, GoalEvent::GivenUp, Some(view), reason);
            }
            _ => {}
        }
    }

    /// The conversation moved: a line of its own in the transcript, a
    /// message of the record's note, never part of an answer.
    pub(super) fn moved(
        &mut self,
        seq: u64,
        answer: Option<&str>,
        from: Option<&str>,
        to: &str,
        initiator: MoveInitiator,
        goal_cleared: bool,
    ) {
        let conversation = self.snapshot.conversation.clone();
        let mut line = Message::blank(
            format!("entry:{seq}"),
            Role::Note,
            answer.map(str::to_string),
            MessageState::Complete,
        );
        first_entry(&mut line, seq, conversation.as_deref());
        line.parts.push(Part::Moved {
            from: from.map(str::to_string),
            to: to.to_string(),
            initiator,
            goal_cleared,
            at_ms: self.at_ms,
        });
        self.snapshot.messages.push(line);
    }

    /// The latest card of the conversation that `is` picks.
    fn card(&mut self, is: impl Fn(&Part) -> bool) -> Option<&mut Part> {
        self.snapshot
            .messages
            .iter_mut()
            .rev()
            .find_map(|m| m.parts.iter_mut().rev().find(|p| is(p)))
    }

    fn approval_asked(&mut self, answer: Option<&str>, id: &str, tool: &str, capability: &str) {
        let card = self.card(|p| matches!(p, Part::Approval { call_id, .. } if call_id == id));
        if let Some(Part::Approval {
            tool: card_tool,
            capability: card_capability,
            ..
        }) = card
        {
            // A card that a server's details made before the host's question
            // arrived takes what the question names.
            if card_tool.is_empty() {
                *card_tool = tool.to_string();
            }
            if card_capability.is_empty() {
                *card_capability = capability.to_string();
            }
        } else {
            self.note(
                answer,
                Part::Approval {
                    call_id: id.to_string(),
                    tool: tool.to_string(),
                    capability: capability.to_string(),
                    state: ApprovalState::Asked,
                    by: None,
                    connector: None,
                    data_sharing: None,
                },
            );
        }
    }

    /// What the server knows of the call (ADR 0014) goes on its card, wherever
    /// the card sits: a later entry replaces the fields it names and keeps
    /// the others. A record that never showed the question gets a card that
    /// names the call's tool when the call is known.
    fn approval_details(
        &mut self,
        answer: Option<&str>,
        id: &str,
        connector: Option<&ConnectorCall>,
        data_sharing: Option<&DataSharing>,
    ) {
        let card = self.card(|p| matches!(p, Part::Approval { call_id, .. } if call_id == id));
        if let Some(Part::Approval {
            connector: card_connector,
            data_sharing: card_sharing,
            ..
        }) = card
        {
            if connector.is_some() {
                *card_connector = connector.cloned();
            }
            if data_sharing.is_some() {
                *card_sharing = data_sharing.cloned();
            }
            return;
        }
        let tool = self
            .find_call(id)
            .map(|c| c.tool.clone())
            .unwrap_or_default();
        self.note(
            answer,
            Part::Approval {
                call_id: id.to_string(),
                tool,
                capability: String::new(),
                state: ApprovalState::Asked,
                by: None,
                connector: connector.cloned(),
                data_sharing: data_sharing.cloned(),
            },
        );
    }

    fn approval_answered(
        &mut self,
        answer: Option<&str>,
        id: &str,
        approved: bool,
        by: Option<&str>,
    ) {
        let decided = if approved {
            ApprovalState::Approved
        } else {
            ApprovalState::Refused
        };
        let card = self.card(|p| matches!(p, Part::Approval { call_id, .. } if call_id == id));
        if let Some(Part::Approval { state, by: who, .. }) = card {
            *state = decided;
            *who = by.map(str::to_string);
            return;
        }
        // Decided in a record that never showed the question: the card
        // names the call's tool when the call is known.
        let tool = self
            .find_call(id)
            .map(|c| c.tool.clone())
            .unwrap_or_default();
        self.note(
            answer,
            Part::Approval {
                call_id: id.to_string(),
                tool,
                capability: String::new(),
                state: decided,
                by: by.map(str::to_string),
                connector: None,
                data_sharing: None,
            },
        );
    }

    pub(super) fn question_asked(
        &mut self,
        answer: Option<&str>,
        id: &str,
        questions: &[String],
        link: Option<&str>,
    ) {
        if self
            .card(|p| matches!(p, Part::Question { id: q, .. } if q == id))
            .is_none()
        {
            self.note(
                answer,
                Part::Question {
                    id: id.to_string(),
                    questions: questions.to_vec(),
                    link: link.map(str::to_string),
                    state: QuestionState::Asked,
                    answer: None,
                },
            );
        }
    }

    pub(super) fn question_answered(&mut self, answer: Option<&str>, id: &str, said: &str) {
        let card = self.card(|p| matches!(p, Part::Question { id: q, .. } if q == id));
        if let Some(Part::Question {
            state, answer: a, ..
        }) = card
        {
            *state = QuestionState::Answered;
            *a = Some(said.to_string());
            return;
        }
        self.note(
            answer,
            Part::Question {
                id: id.to_string(),
                questions: Vec::new(),
                link: None,
                state: QuestionState::Answered,
                answer: Some(said.to_string()),
            },
        );
    }

    fn goal_card(
        &mut self,
        answer: Option<&str>,
        event: GoalEvent,
        goal: Option<crate::snapshot::GoalView>,
        note: &str,
    ) {
        self.note(
            answer,
            Part::Goal {
                event,
                goal,
                note: (!note.is_empty()).then(|| note.to_string()),
            },
        );
    }
}
