// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements human oversight of autonomous agent work for
// its clients. If your team needs expertise in steering and controlling
// running agents safely then you can procure our services by sending an
// email to info@swedishembedded.com.
//! What a person can do now, and where a composed message goes
//! (SL-SPEC-004 7.5, 7.6).
//!
//! An action that the host or the service cannot carry out is never offered
//! as available: it comes with the reason instead (ACT-1). A destination
//! names a step execution and its attempt, never a step name (DST-2), and a
//! destination that ended is reported as such, with the valid choices,
//! never silently replaced by another (DST-3).

use serde::{Deserialize, Serialize};

use crate::snapshot::{Attention, Lifecycle, Part, Snapshot, StepKey, StepStatus};

/// What the host and the service carry out, as they announced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// A running answer takes a steering message.
    pub steer: bool,
    /// Loops run, and take loop commands (pause, resume, edit, steer a step).
    pub loops: bool,
    /// An uncertain task is resolved by a person's decision.
    pub resolve: bool,
    /// The person controls the goal (change, clear, mark met).
    pub goals: bool,
    /// A thread can be forked from a message.
    pub fork: bool,
    /// The host holds a loop in the conversation and takes its plan actions
    /// (`conversation-loops`): open, start the held plan, fill, rerun, close.
    #[serde(default)]
    pub conversation_loops: bool,
}

impl Capabilities {
    /// Everything this release of sven carries out.
    #[must_use]
    pub fn all() -> Self {
        Self {
            steer: true,
            loops: true,
            resolve: true,
            goals: true,
            fork: true,
            conversation_loops: true,
        }
    }
}

/// What the person has selected.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Selection {
    /// Nothing in particular: the conversation.
    Conversation,
    Message {
        key: String,
    },
    Tool {
        call_id: String,
    },
    Run {
        run: String,
    },
    Step {
        key: StepKey,
    },
    /// An item that waits for the person, by its id ([`Attention::id`]).
    Attention {
        id: String,
    },
}

/// What a person can do (SL-SPEC-004 7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Discuss,
    Steer,
    ChangeGoal,
    ClearGoal,
    MarkGoalMet,
    ChangePlan,
    Pause,
    Resume,
    Approve,
    Reject,
    Block,
    Answer,
    ResolveDone,
    ResolveRedo,
    ResolveSkip,
    Retry,
    /// Start the plan the conversation holds (or a new run of it).
    Start,
    /// Run a completed or skipped step again (RER-1).
    Rerun,
    /// Leave a stale step as it is (RER-2).
    KeepStale,
    /// Stop the running step: it rests Blocked as "stopped by you" (UNB-3).
    StopStep,
    /// Give a field its value (FLD-7).
    Fill,
    /// Remove the loop from the conversation.
    Close,
    /// Save the plan as a loop, or update the saved loop it came from.
    Save,
    /// Save the plan as a new loop although it came from a saved one.
    SaveNew,
    Cancel,
    Fork,
    Open,
}

/// One action for the selection: available, or not and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Availability {
    pub action: Action,
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

fn yes(action: Action) -> Availability {
    Availability {
        action,
        available: true,
        reason: None,
    }
}

fn no(action: Action, reason: impl Into<String>) -> Availability {
    Availability {
        action,
        available: false,
        reason: Some(reason.into()),
    }
}

fn when(action: Action, ok: bool, reason: &str) -> Availability {
    if ok {
        yes(action)
    } else {
        no(action, reason)
    }
}

const NEWER_SVEN: &str = "This computer needs a newer version of sven to";

/// The actions for `selection` in `snapshot`, in the order a surface offers
/// them: the primary action first.
#[must_use]
pub fn available_actions(
    snapshot: &Snapshot,
    selection: &Selection,
    caps: Capabilities,
) -> Vec<Availability> {
    match selection {
        Selection::Conversation => conversation_actions(snapshot, caps),
        Selection::Message { .. } => vec![
            yes(Action::Open),
            when(
                Action::Fork,
                caps.fork,
                &format!("{NEWER_SVEN} fork a conversation"),
            ),
        ],
        Selection::Tool { .. } => vec![yes(Action::Open)],
        Selection::Run { run } => run_actions(snapshot, run, caps),
        Selection::Step { key } => step_actions(snapshot, key, caps),
        Selection::Attention { id } => match snapshot.attention.iter().find(|a| &a.id() == id) {
            Some(item) => attention_actions(item, caps),
            None => vec![no(Action::Open, "It was already decided")],
        },
    }
}

fn conversation_actions(snapshot: &Snapshot, caps: Capabilities) -> Vec<Availability> {
    let working = snapshot.activity.working;
    let goal_active = snapshot.goal.as_ref().is_some_and(|g| g.status == "active");
    let mut out = vec![yes(Action::Discuss)];
    out.push(if !working {
        no(Action::Steer, "Nothing is running to steer")
    } else {
        when(
            Action::Steer,
            caps.steer,
            &format!("{NEWER_SVEN} steer a running answer"),
        )
    });
    out.push(when(
        Action::Cancel,
        working || snapshot.active_run().is_some(),
        "Nothing is running",
    ));
    for action in [Action::ChangeGoal, Action::ClearGoal, Action::MarkGoalMet] {
        out.push(if !goal_active {
            no(action, "No goal is active")
        } else {
            when(action, caps.goals, &format!("{NEWER_SVEN} change a goal"))
        });
    }
    if let Some(run) = snapshot.active_run() {
        out.extend(run_actions(snapshot, &run.run, caps));
    }
    out.push(when(
        Action::Fork,
        caps.fork && !snapshot.messages.is_empty(),
        "There is nothing to fork yet",
    ));
    out
}

fn run_actions(snapshot: &Snapshot, run: &str, caps: Capabilities) -> Vec<Availability> {
    let Some(view) = snapshot.runs.iter().find(|r| r.run == run) else {
        return vec![no(Action::Open, "The run is not in this conversation")];
    };
    if !caps.loops {
        let reason = format!("{NEWER_SVEN} control a running loop");
        return [Action::ChangePlan, Action::Pause, Action::Resume]
            .into_iter()
            .map(|a| no(a, &reason))
            .collect();
    }
    match view.lifecycle {
        Lifecycle::Running => vec![
            yes(Action::ChangePlan),
            yes(Action::Pause),
            no(Action::Resume, "It is running"),
        ],
        Lifecycle::Paused => vec![
            yes(Action::ChangePlan),
            no(Action::Pause, "It is paused"),
            yes(Action::Resume),
        ],
        Lifecycle::Ended => {
            let reason = "The run has ended";
            vec![
                no(Action::ChangePlan, reason),
                no(Action::Pause, reason),
                no(Action::Resume, reason),
            ]
        }
    }
}

fn step_actions(snapshot: &Snapshot, key: &StepKey, caps: Capabilities) -> Vec<Availability> {
    let Some(step) = snapshot.step(key) else {
        return vec![no(
            Action::Steer,
            "The step execution is not in this conversation",
        )];
    };
    let run_active = snapshot
        .runs
        .iter()
        .any(|r| r.run == key.run && r.lifecycle != Lifecycle::Ended);
    let running = step.status == StepStatus::Running && run_active;
    let ended = format!("{} attempt {} has ended", key.step, key.attempt);
    let loops = |action: Action, ok: bool, otherwise: &str| -> Availability {
        if !caps.loops {
            no(action, format!("{NEWER_SVEN} control a running loop"))
        } else {
            when(action, ok, otherwise)
        }
    };
    let goal_active = step.goal.as_ref().is_some_and(|g| g.status == "active");
    let mut out = vec![loops(Action::Steer, running, &ended)];
    for action in [Action::ChangeGoal, Action::ClearGoal, Action::MarkGoalMet] {
        out.push(loops(
            action,
            running && goal_active,
            if running {
                "The step has no active goal"
            } else {
                &ended
            },
        ));
    }
    out.push(loops(
        Action::Retry,
        step.status == StepStatus::Failed && run_active,
        "Only a failed attempt of a run that has not ended can be retried",
    ));
    out.push(yes(Action::Open));
    out
}

fn attention_actions(item: &Attention, caps: Capabilities) -> Vec<Availability> {
    match item {
        Attention::Approval { .. } => vec![yes(Action::Approve), yes(Action::Reject)],
        Attention::Question { .. } => vec![yes(Action::Answer)],
        Attention::Gate { .. } => vec![
            yes(Action::Approve),
            yes(Action::Reject),
            yes(Action::Block),
        ],
        Attention::Uncertain { .. } => [
            Action::ResolveDone,
            Action::ResolveRedo,
            Action::ResolveSkip,
        ]
        .into_iter()
        .map(|a| {
            when(
                a,
                caps.resolve,
                &format!("{NEWER_SVEN} resolve an interrupted operation"),
            )
        })
        .collect(),
    }
}

/// Where the composer's text goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Destination {
    /// A message of the conversation, which changes no objective.
    Discuss,
    /// Instructions to the agent of one step execution and attempt.
    Steer { key: StepKey, label: String },
    /// A change of the run's future steps, which the agent makes with the
    /// edit tool.
    ChangePlan { run: String },
    /// The selected destination is no longer valid: the draft is kept and
    /// the person chooses one of `offers` (DST-3).
    Invalid {
        reason: String,
        offers: Vec<Destination>,
    },
}

/// The label of a steering destination: "Steering <step>, attempt <n>".
#[must_use]
pub fn steer_label(key: &StepKey) -> String {
    let item = key
        .item
        .as_deref()
        .map(|i| format!(" ({i})"))
        .unwrap_or_default();
    if key.attempt > 1 {
        format!("Steering {}{item}, attempt {}", key.step, key.attempt)
    } else {
        format!("Steering {}{item}", key.step)
    }
}

/// Where the composer's text goes for `selection` (SL-SPEC-004 7.6).
#[must_use]
pub fn resolve_destination(snapshot: &Snapshot, selection: &Selection) -> Destination {
    match selection {
        Selection::Step { key } => {
            let running = snapshot
                .step(key)
                .is_some_and(|s| s.status == StepStatus::Running)
                && snapshot
                    .runs
                    .iter()
                    .any(|r| r.run == key.run && r.lifecycle != Lifecycle::Ended);
            if running {
                return Destination::Steer {
                    key: key.clone(),
                    label: steer_label(key),
                };
            }
            let mut offers = Vec::new();
            if let Some(run) = snapshot
                .runs
                .iter()
                .find(|r| r.run == key.run && r.lifecycle != Lifecycle::Ended)
            {
                if let Some(current) = run.current() {
                    offers.push(Destination::Steer {
                        key: current.key.clone(),
                        label: steer_label(&current.key),
                    });
                }
                offers.push(Destination::ChangePlan {
                    run: run.run.clone(),
                });
            }
            offers.push(Destination::Discuss);
            Destination::Invalid {
                reason: format!("{} attempt {} has ended", key.step, key.attempt),
                offers,
            }
        }
        Selection::Run { run } => match snapshot.runs.iter().find(|r| &r.run == run) {
            Some(r) if r.lifecycle != Lifecycle::Ended => {
                Destination::ChangePlan { run: run.clone() }
            }
            _ => Destination::Invalid {
                reason: "The run has ended".to_string(),
                offers: vec![Destination::Discuss],
            },
        },
        _ => Destination::Discuss,
    }
}

impl Snapshot {
    /// The ids of the tool calls a selection stands for, oldest first: a
    /// tool call itself, the calls made while a step execution ran, or
    /// those of every step of a run (SL-SPEC-012 SEL-3). None for any
    /// other selection.
    #[must_use]
    pub fn calls_of(&self, selection: &Selection) -> Vec<String> {
        use Selection;
        let of = |keep: &dyn Fn(&StepKey) -> bool| -> Vec<String> {
            self.messages
                .iter()
                .flat_map(|m| m.parts.iter())
                .filter_map(|p| match p {
                    Part::Tool(call) if call.step.as_ref().is_some_and(&keep) => {
                        Some(call.call_id.clone())
                    }
                    _ => None,
                })
                .collect()
        };
        match selection {
            Selection::Tool { call_id } => vec![call_id.clone()],
            Selection::Step { key } => of(&|k| k == key),
            Selection::Run { run } => of(&|k| &k.run == run),
            _ => Vec::new(),
        }
    }
}
