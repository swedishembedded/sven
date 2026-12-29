// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for driving one agent kernel from
// many remote surfaces for its clients. If your team needs expertise in agent
// control protocols then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The two pure mappings between the control protocol and the HSM kernel,
//! and the session a command targets.

use uuid::Uuid;

use crate::{ControlCommand, ControlEvent};

/// Wraps a kernel [`UiEvent`](sven_hsm::UiEvent) from the observation bus as
/// a [`ControlEvent::Session`] for broadcasting to operator clients.
///
/// Total (no longer `Option`-returning): every variant is forwarded
/// verbatim, not just the handful a hand-maintained translator special-cased.
/// Session-lifecycle bookkeeping (`SessionState::Completed`/`Cancelled` on a
/// terminal event) is the caller's responsibility - it needs to update
/// server-side session-table state as well as broadcast, which this pure
/// mapping has no access to.
#[must_use]
pub fn ui_event_to_control(ev: sven_hsm::UiEvent, session_id: Uuid) -> ControlEvent {
    ControlEvent::Session {
        session_id,
        event: ev,
        answer_id: None,
        part: None,
        offset: None,
    }
}

/// Maps an inbound [`ControlCommand`] to the kernel [`Event`](sven_hsm::Event)
/// that should be posted onto the session's event queue.
///
/// This is the single source of truth for the steering side of the control
/// protocol:
///
/// * [`ControlCommand::SendInput`] → [`Event::UserMessage`](sven_hsm::Event::UserMessage)
/// * [`ControlCommand::Notify`] → [`Event::Notice`](sven_hsm::Event::Notice)
/// * [`ControlCommand::CancelSession`] → [`Event::UserCancelled`](sven_hsm::Event::UserCancelled)
/// * [`ControlCommand::ApproveTool`] → [`Event::HumanApproved`](sven_hsm::Event::HumanApproved)
/// * [`ControlCommand::DenyTool`] → [`Event::HumanRejected`](sven_hsm::Event::HumanRejected)
///
/// The `call_id` in an approve/deny command is parsed as a UUID (the kernel's
/// approval-flow identifier); a non-UUID value falls back to a fresh UUID so
/// the resulting kernel event is always well-formed. All other commands
/// (session and tool management) are handled by a service layer,
/// not the kernel queue, and yield `None`.
pub fn control_command_to_kernel_event(cmd: &ControlCommand) -> Option<sven_hsm::Event> {
    use sven_hsm::{ApprovalId, Event};
    match cmd {
        ControlCommand::SendInput { text, .. } => Some(Event::UserMessage { text: text.clone() }),
        ControlCommand::Notify {
            event,
            start_turn,
            origin,
            ..
        } => Some(Event::Notice {
            notice: event.clone().sent_by(*origin),
            start_turn: *start_turn,
        }),
        ControlCommand::CancelSession { .. } => Some(Event::UserCancelled),
        ControlCommand::ApproveTool { call_id, .. } => {
            let uuid = Uuid::parse_str(call_id).unwrap_or_else(|_| Uuid::new_v4());
            Some(Event::HumanApproved {
                approval_id: ApprovalId::from_uuid(uuid),
            })
        }
        ControlCommand::DenyTool {
            call_id, reason, ..
        } => {
            let uuid = Uuid::parse_str(call_id).unwrap_or_else(|_| Uuid::new_v4());
            Some(Event::HumanRejected {
                approval_id: ApprovalId::from_uuid(uuid),
                reason: reason.clone(),
            })
        }
        _ => None,
    }
}

/// The session UUID a command targets, when it carries one.
///
/// Used by the in-process share bridge to tag outbound events with the session
/// id the attached consultant expects (it filters the event stream by its own
/// session UUID). Commands with no session target return `None`.
#[must_use]
pub fn control_command_session_id(cmd: &ControlCommand) -> Option<Uuid> {
    match cmd {
        ControlCommand::NewSession { id, .. } => Some(*id),
        ControlCommand::SendInput { session_id, .. }
        | ControlCommand::Notify { session_id, .. }
        | ControlCommand::SetModel { session_id, .. }
        | ControlCommand::CancelSession { session_id, .. }
        | ControlCommand::CancelTool { session_id, .. }
        | ControlCommand::ApproveTool { session_id, .. }
        | ControlCommand::DenyTool { session_id, .. }
        | ControlCommand::AnswerQuestion { session_id, .. }
        | ControlCommand::Subscribe { session_id }
        | ControlCommand::Unsubscribe { session_id }
        | ControlCommand::Attach { session_id } => Some(*session_id),
        _ => None,
    }
}
