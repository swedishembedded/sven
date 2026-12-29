// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in visible agent plans across terminals, browsers and editors
// then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The pane's header: the caption and the main button of each loop state, and
//! the pane of a plan still being written or still being read.

use sven_vocab::loop_plan::ChangedBy;

use super::menu::control;
use super::{Control, LoopPane, LoopState, PaneHeader, PaneRow};
use crate::actions::Action;
use crate::snapshot::{PlanView, Snapshot};

/// The pane of a conversation whose journal is still being read: a surface
/// that knows the conversation holds a loop sets [`Snapshot::loading`].
pub(super) fn loading_pane() -> LoopPane {
    LoopPane {
        header: PaneHeader {
            name: String::new(),
            state: LoopState::Ready,
            steps: 0,
            current: None,
            caption: "Loading the plan".to_string(),
            main: control(Action::Start, "Play", false, "Loading the plan"),
            building: false,
            loading: true,
            elapsed_ms: None,
        },
        revision: 0,
        by: None,
        source: None,
        differs_from_source: false,
        rows: Vec::new(),
        fields: Vec::new(),
        menu: Vec::new(),
    }
}

/// Whether the model is writing the plan in the answer in flight: the
/// revision came from the model, in the answer that is still being written.
pub(super) fn is_building(snapshot: &Snapshot, plan: &PlanView) -> bool {
    snapshot.activity.working
        && matches!(
            plan.by,
            Some(ChangedBy::ModelInPersonTurn | ChangedBy::ModelInLoopTurn)
        )
        && plan.answer_id == snapshot.activity.answer_id
}

/// A time in words, from whole seconds up: "45 s", "14 min", "2 h 5 min".
fn duration_words(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0..=59 => format!("{seconds} s"),
        60..=3599 => format!("{} min", seconds / 60),
        _ => match (seconds / 3600, seconds % 3600 / 60) {
            (h, 0) => format!("{h} h"),
            (h, m) => format!("{h} h {m} min"),
        },
    }
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// The caption under the name and the main button of a loop in `state`.
pub(super) fn caption_and_main(
    state: LoopState,
    building: bool,
    rows: &[PaneRow],
    current: Option<usize>,
    values_to_find: usize,
    elapsed_ms: Option<u64>,
) -> (String, Control) {
    let steps = rows.len();
    let at = current.unwrap_or(steps);
    match state {
        LoopState::Ready if building => (
            "sven is writing the plan".to_string(),
            control(Action::Start, "Play", steps > 0, "The plan has no steps"),
        ),
        LoopState::Ready => (
            format!(
                "{steps} {} · {values_to_find} {} to find",
                plural(steps, "step", "steps"),
                plural(values_to_find, "value", "values")
            ),
            control(Action::Start, "Play", steps > 0, "The plan has no steps"),
        ),
        LoopState::Running => (
            current
                .and_then(|n| rows.get(n - 1))
                .map(|r| r.title.clone())
                .unwrap_or_default(),
            control(Action::Pause, "Pause", true, ""),
        ),
        LoopState::Paused => (
            format!("Paused at step {at}"),
            control(Action::Resume, "Play", true, ""),
        ),
        LoopState::Blocked => (
            "Needs you".to_string(),
            control(
                Action::Resume,
                "Play",
                false,
                &format!("Choose what to do at step {at}"),
            ),
        ),
        LoopState::Completed => (
            match elapsed_ms.filter(|ms| *ms >= 1000) {
                Some(ms) => format!(
                    "Done · {steps} {} · {}",
                    plural(steps, "step", "steps"),
                    duration_words(ms)
                ),
                None => format!("Done · {steps} {}", plural(steps, "step", "steps")),
            },
            control(Action::Start, "Run again", true, ""),
        ),
        LoopState::Cancelled => (
            format!("Stopped at step {at}"),
            control(Action::Start, "Run again", true, ""),
        ),
    }
}
