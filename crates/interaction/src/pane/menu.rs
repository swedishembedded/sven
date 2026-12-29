// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The actions of the pane: the buttons, the header's menu and the actions of
//! a row, each shown with whether it works now and why not.

use super::{Control, PaneRow, RowState};
use crate::actions::{Action, Availability};
use crate::snapshot::PlanView;

const UPDATE_SVEN: &str = "Update sven on this computer to run loops here.";

pub(super) fn control(action: Action, label: &str, ok: bool, reason: &str) -> Control {
    Control {
        action,
        label: label.to_string(),
        available: ok,
        reason: (!ok).then(|| reason.to_string()),
    }
}

pub(super) fn availability(action: Action, ok: bool, reason: &str) -> Availability {
    Availability {
        action,
        available: ok,
        reason: (!ok).then(|| reason.to_string()),
    }
}

/// The header's menu (SAV-1): "Save as loop" without a source; "Update" and
/// "Save as a new loop" when the plan has one and differs from it.
pub(super) fn plan_menu(
    plan: &PlanView,
    differs_from_source: bool,
    ended: bool,
) -> Vec<Availability> {
    vec![
        availability(
            Action::Save,
            plan.source.is_none() || differs_from_source,
            "The plan is the saved loop",
        ),
        availability(
            Action::SaveNew,
            plan.source.is_some() && differs_from_source,
            "The plan has no saved loop to differ from",
        ),
        availability(Action::Cancel, !ended, "No run is active"),
        availability(Action::Close, ended, "A run has not ended"),
    ]
}

/// A sven too old to run conversation loops shows every action as unavailable
/// and says to update it.
pub(super) fn require_update(main: &mut Control, menu: &mut [Availability], rows: &mut [PaneRow]) {
    main.available = false;
    main.reason = Some(UPDATE_SVEN.to_string());
    for item in menu {
        item.available = false;
        item.reason = Some(UPDATE_SVEN.to_string());
    }
    for row in rows {
        for a in &mut row.actions {
            a.available = false;
            a.reason = Some(UPDATE_SVEN.to_string());
        }
    }
}

/// The message a host that takes no steering cannot carry: a row offers no
/// message to its step there, and says why (STR-6).
pub(super) const NO_STEER: &str = "this host takes no message to a running step";

/// Marks every row's `steer` unavailable, a for-each's body included.
pub(super) fn without_steer(rows: &mut [PaneRow]) {
    for row in rows {
        for a in &mut row.actions {
            if a.action == Action::Steer {
                a.available = false;
                a.reason = Some(NO_STEER.to_string());
            }
        }
        without_steer(&mut row.body);
    }
}

/// The actions of a row, shown only when available (PAN-13).
pub(super) fn row_actions(state: RowState, stale: bool) -> Vec<Availability> {
    let yes = |a| availability(a, true, "");
    match state {
        RowState::Pending | RowState::WaitingForValues => vec![yes(Action::ChangePlan)],
        // A check is a command: only a model's turn has something to stop.
        RowState::Checking => vec![yes(Action::Steer)],
        RowState::Running | RowState::Repairing => vec![yes(Action::Steer), yes(Action::StopStep)],
        RowState::Blocked => vec![
            yes(Action::Retry),
            yes(Action::ResolveDone),
            yes(Action::ResolveSkip),
        ],
        RowState::Completed | RowState::Skipped if stale => {
            vec![yes(Action::Rerun), yes(Action::KeepStale)]
        }
        RowState::Completed | RowState::Skipped => vec![yes(Action::Rerun)],
        RowState::Failed => vec![yes(Action::Retry)],
    }
}
