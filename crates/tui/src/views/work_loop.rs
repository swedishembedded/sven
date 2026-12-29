// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements plans that a person can see, steer and trust
// while an agent works through them, for its clients. If your team needs
// expertise in terminal interfaces for agent loops then you can procure our
// services by sending an email to info@swedishembedded.com.
//! The work view's loop (SL-SPEC-014 TRM-1, TRM-4): what the interaction
//! model's loop pane says, as rows of the tree view, a header line and a line
//! of values, and the commands each action stands for. Nothing here derives a
//! step's state or whether an action works: the pane says, with the reason.

use sven_frontend::LoopAction;
use sven_interaction::actions::{Action as Do, Availability};
use sven_interaction::pane::FieldState;
use sven_interaction::{LoopPane, LoopState, PaneRow, RowState};
use sven_vocab::loop_plan::ValueSource;
use sven_vocab::Resolution;

use crate::ui::work_view::ViewRow;

/// Every row of the pane in the order it is listed, with the depth it is
/// drawn at: a for-each's body is listed once under it.
pub(super) fn flat(pane: &LoopPane) -> Vec<(u8, &PaneRow)> {
    fn walk<'a>(rows: &'a [PaneRow], depth: u8, out: &mut Vec<(u8, &'a PaneRow)>) {
        for row in rows {
            out.push((depth, row));
            walk(&row.body, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(&pane.rows, 0, &mut out);
    out
}

/// The word a state is shown as; "needs you" is the attention state of the
/// work view's tree.
pub(super) fn state_word(state: RowState) -> &'static str {
    match state {
        RowState::Pending => "pending",
        RowState::WaitingForValues => "waiting",
        RowState::Running => "running",
        RowState::Checking => "checking",
        RowState::Repairing => "repairing",
        RowState::Blocked => "needs you",
        RowState::Completed => "completed",
        RowState::Failed => "failed",
        RowState::Skipped => "skipped",
    }
}

/// The pane's rows as the tree view draws them, with the lines a row opens
/// to (PAN-12): its grey line, marks, attempt, verdict, checks.
pub(super) fn view_rows(pane: &LoopPane) -> Vec<ViewRow> {
    flat(pane)
        .into_iter()
        .map(|(depth, row)| {
            let mut detail = Vec::new();
            if !row.line.is_empty() {
                detail.push(row.line.clone());
            }
            let mut marks = Vec::new();
            if row.attempt > 1 {
                marks.push(format!("attempt {}", row.attempt));
            }
            if row.stale {
                marks.push("stale".to_string());
            }
            if row.not_checked {
                marks.push("not checked".to_string());
            }
            if row.protected {
                marks.push("protected".to_string());
            }
            if !marks.is_empty() {
                detail.push(marks.join(" · "));
            }
            if !row.done.is_empty() {
                detail.push(format!("done when: {}", row.done));
            }
            if let Some(verdict) = &row.verdict {
                if !verdict.text.is_empty() {
                    detail.push(format!("verdict: {}", verdict.text));
                }
            }
            if let Some(counts) = &row.counts {
                detail.push(format!(
                    "{} items · {} done · {} running · {} blocked · {} failed",
                    counts.total, counts.done, counts.running, counts.blocked, counts.failed
                ));
            }
            ViewRow {
                depth,
                label: format!("{}. {}", row.number, row.title),
                state: state_word(row.state).to_string(),
                progress: None,
                detail,
            }
        })
        .collect()
}

/// The state of the loop in a word.
fn loop_word(state: LoopState) -> &'static str {
    match state {
        LoopState::Ready => "ready",
        LoopState::Running => "running",
        LoopState::Paused => "paused",
        LoopState::Blocked => "needs you",
        LoopState::Completed => "done",
        LoopState::Cancelled => "stopped",
    }
}

/// The header line (section 17.2): the name, the state, where the loop
/// stands, the main control, and the caption.
pub(super) fn header(pane: &LoopPane) -> String {
    let h = &pane.header;
    let at = match h.current {
        Some(n) => format!("step {n}/{}", h.steps),
        None => format!("{} steps", h.steps),
    };
    let control = if h.main.available {
        format!("[{}]", h.main.label)
    } else {
        format!(
            "[{}: {}]",
            h.main.label,
            h.main.reason.clone().unwrap_or_default()
        )
    };
    format!(
        "{} · {} · {at} · {} · {control}",
        h.name,
        loop_word(h.state),
        h.caption
    )
}

/// Where a value came from, in the word a chip shows.
fn source_word(source: ValueSource) -> &'static str {
    match source {
        ValueSource::Person => "you",
        ValueSource::Model => "sven",
        ValueSource::Command => "command",
        ValueSource::Default => "default",
        _ => "",
    }
}

/// The values line (PAN-17): each field with a short form of its value and
/// its source, or who fills it and when.
pub(super) fn values(pane: &LoopPane) -> String {
    if pane.fields.is_empty() {
        return String::new();
    }
    let chips: Vec<String> = pane
        .fields
        .iter()
        .map(|f| match &f.state {
            FieldState::Filled { value, source, .. } => {
                let short: String = value.chars().take(24).collect();
                let more = if value.chars().count() > 24 {
                    "…"
                } else {
                    ""
                };
                format!("{}={short}{more} ({})", f.name, source_word(*source))
            }
            FieldState::Waiting { who } => format!("{} · {who}", f.name),
        })
        .collect();
    format!("Values: {}", chips.join(" · "))
}

/// An action in words for the list of actions.
pub(super) fn action_words(action: Do) -> &'static str {
    match action {
        Do::Start => "play",
        Do::Pause => "pause",
        Do::Resume => "play",
        Do::Retry | Do::ResolveRedo => "try again",
        Do::ResolveDone => "mark done",
        Do::ResolveSkip => "skip",
        Do::Rerun => "run again",
        Do::KeepStale => "leave it",
        Do::StopStep => "stop here",
        Do::Steer => "steer",
        Do::ChangePlan => "change the step",
        Do::Save => "save",
        Do::SaveNew => "save as new",
        Do::Close => "remove the loop",
        Do::Cancel => "stop the run",
        _ => "other",
    }
}

/// The loop command a row's action stands for, or none for an action that is
/// not a command of the loop (steering and changing a step are messages).
pub(super) fn command(action: Do, row: &PaneRow) -> Option<LoopAction> {
    let step = row.name.clone();
    Some(match action {
        Do::Retry if row.state == RowState::Failed => LoopAction::Rerun {
            step,
            item: None,
            with_stale: false,
            confirm: false,
        },
        Do::Retry | Do::ResolveRedo => LoopAction::Resolve {
            task: step,
            decision: Resolution::Redo,
            by: None,
        },
        Do::ResolveDone => LoopAction::Resolve {
            task: step,
            decision: Resolution::Done,
            by: None,
        },
        Do::ResolveSkip => LoopAction::Resolve {
            task: step,
            decision: Resolution::Skip,
            by: None,
        },
        Do::Rerun => LoopAction::Rerun {
            step,
            item: None,
            with_stale: false,
            confirm: false,
        },
        Do::KeepStale => LoopAction::KeepStale { step },
        Do::StopStep => LoopAction::StopStep { step },
        _ => return None,
    })
}

/// The loop command of the header's main control.
pub(crate) fn main_command(action: Do) -> Option<LoopAction> {
    Some(match action {
        Do::Start => LoopAction::Start {
            revision: String::new(),
            digest: None,
            inputs: serde_json::json!({}),
            thread: "main".to_string(),
        },
        Do::Pause => LoopAction::Pause,
        Do::Resume => LoopAction::Resume,
        _ => return None,
    })
}

/// A save of the plan, kept as a loop or as a template (SAV-1, SAV-7).
pub(super) fn save(template: bool) -> LoopAction {
    LoopAction::Save {
        name: None,
        as_new: false,
        template,
        keep_literals: false,
    }
}

/// The availability of `action` for `row`, or why not.
pub(super) fn offered(row: &PaneRow, action: Do) -> Result<(), String> {
    match row
        .actions
        .iter()
        .find(|a: &&Availability| a.action == action)
    {
        Some(a) if a.available => Ok(()),
        Some(a) => Err(a
            .reason
            .clone()
            .unwrap_or_else(|| "not available now".into())),
        None => Err("not offered for the selected step".into()),
    }
}
