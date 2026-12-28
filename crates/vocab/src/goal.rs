// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agents that keep working toward an
// objective until it is verifiably done for its clients. If your team needs
// expertise in supervised, long-running agent work then you can procure our
// services by sending an email to info@swedishembedded.com.
//! A standing goal: what a session keeps working toward, and how it stands.
//!
//! A person sets a goal (`/goal <objective>`); the session's machine then
//! takes turn after turn toward it until it is done, blocked, paused or out
//! of turns. This module only names the data - the record ([`Goal`]), what a
//! person can ask of it ([`GoalCommand`]), what the model may report about it
//! ([`GoalReport`]) and how a surface is told ([`GoalUpdate`]). Every decision
//! is the machine's (`sven_machines::machines::goal`).
//!
//! The model never decides that a goal is done or blocked. It may *report*
//! either; a report of completion is believed only when no check is set, and
//! then the goal is marked unverified. A blocker ends a goal only once the
//! same blocker has been reported on [`BLOCKED_AFTER`] consecutive turns.

use serde::{Deserialize, Serialize};

/// Goal turns a goal gets when the person names no budget.
pub const DEFAULT_MAX_TURNS: u32 = 20;
/// The most goal turns a person may grant at once.
pub const MAX_TURNS_LIMIT: u32 = 500;
/// The word that asks for a goal with no turn budget.
pub const UNLIMITED_TURNS: &str = "unlimited";
/// The tool the model sets the goal with when the person asks it to
/// (`set_goal`). Named here because the machine that honours it and the
/// tool that offers it live in crates that cannot depend on each other.
pub const SET_GOAL_TOOL: &str = "set_goal";
/// The tool the model reports on the goal with (`update_goal`).
pub const UPDATE_GOAL_TOOL: &str = "update_goal";

/// Consecutive goal turns that must report the same blocker before the
/// session's goal is blocked ([`Goal::blocked_after`] of a new goal). One
/// report is often a step the model can recover from itself.
pub const BLOCKED_AFTER: u32 = 3;
/// The same count for a step of a loop that drives a conversation: the step's
/// check is the model's own verdict, so the first `blocked` verdict blocks it.
pub const STEP_BLOCKED_AFTER: u32 = 1;
/// Consecutive goal turns without any action (no tool call, no report) after
/// which the goal is blocked: nothing is moving it any more.
pub const IDLE_AFTER: u32 = 3;
/// How long a goal's check may run when the person names no limit, seconds.
pub const DEFAULT_CHECK_TIMEOUT_SECS: u64 = 600;
/// The longest an objective may be, in characters.
pub const MAX_OBJECTIVE_CHARS: usize = 4_000;
/// The longest a field of a report may be, in characters: enough for an
/// error message and a paragraph, not a log.
pub const MAX_REPORT_FIELD_CHARS: usize = 2_000;

/// The turns a person grants a goal: a number, or no limit.
///
/// Written as a number or as the word [`UNLIMITED_TURNS`], in a `/goal` line,
/// a `--goal-turns` flag, a `set_goal` call and a [`GoalCommand`]'s JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnBudget {
    /// At most this many turns (a positive number; the machine keeps it in
    /// `1..=`[`MAX_TURNS_LIMIT`]).
    Limited(u32),
    /// No turn budget: the goal never stops as out of turns.
    Unlimited,
}

impl TurnBudget {
    /// The budget a [`Goal`] records: `None` for no limit.
    #[must_use]
    pub fn max_turns(self) -> Option<u32> {
        match self {
            Self::Limited(n) => Some(n),
            Self::Unlimited => None,
        }
    }
}

impl std::str::FromStr for TurnBudget {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        if text.eq_ignore_ascii_case(UNLIMITED_TURNS) {
            return Ok(Self::Unlimited);
        }
        match text.parse::<u32>() {
            Ok(n) if n > 0 => Ok(Self::Limited(n)),
            _ => Err(format!(
                "turns take a positive number or `{UNLIMITED_TURNS}`, not `{text}`"
            )),
        }
    }
}

impl Serialize for TurnBudget {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Limited(n) => serializer.serialize_u32(*n),
            Self::Unlimited => serializer.serialize_str(UNLIMITED_TURNS),
        }
    }
}

impl<'de> Deserialize<'de> for TurnBudget {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Number(u32),
            Word(String),
        }
        match Wire::deserialize(deserializer)? {
            Wire::Number(n) => Ok(Self::Limited(n)),
            Wire::Word(word) => word.parse().map_err(serde::de::Error::custom),
        }
    }
}

/// Where a goal stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    /// The session is working toward it: every turn that ends is followed by
    /// the next, until something below holds.
    Active,
    /// Stopped by the person, by a cancelled turn, by a failure the session
    /// could not recover from, or by a restart. `/goal resume` continues it.
    Paused,
    /// The same obstacle stopped every attempt; [`Goal::blocker`] says what
    /// is needed. `/goal resume` continues it once that is done.
    Blocked,
    /// Done: the check passed, or (with no check set) the model reported it
    /// done ([`Goal::verified`] says which).
    Completed,
    /// Its turns ran out first. `/goal resume` grants a fresh budget.
    BudgetExhausted,
}

impl GoalStatus {
    /// Whether the session is still working toward the goal.
    #[must_use]
    pub fn is_active(self) -> bool {
        self == Self::Active
    }

    /// Whether `/goal resume` can continue a goal in this status.
    #[must_use]
    pub fn is_resumable(self) -> bool {
        matches!(self, Self::Paused | Self::Blocked | Self::BudgetExhausted)
    }

    /// The status in a few words, for a person.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paused => "paused",
            Self::Blocked => "blocked",
            Self::Completed => "completed",
            Self::BudgetExhausted => "out of turns",
        }
    }
}

/// The command that decides whether a goal is done: run in the session's
/// project, it passes when it exits with status 0 within its time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalCheck {
    /// The program and its arguments, run without a shell of its own.
    pub argv: Vec<String>,
    /// How long it may run, in seconds.
    pub timeout_secs: u64,
}

/// What the last run of a goal's check found.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum CheckResult {
    /// It exited with status 0.
    Passed,
    /// It ran and did not pass; `detail` is the end of what it printed.
    Failed {
        /// Why, for the model and the person.
        detail: String,
    },
    /// No verdict: it could not be started, or nothing could run it.
    Unknown {
        /// Why, for the person.
        detail: String,
    },
}

/// What the person must know to unblock a goal, and what was done before.
///
/// The fields a person needs to act and the session needs to resume: what
/// failed and why, what it rests on, what is done and what is not, what is
/// asked of them, and what has to be true before work goes on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockerReport {
    /// The operation that cannot be done and the obstacle.
    pub blocker: String,
    /// The error messages and results that show it.
    #[serde(default)]
    pub evidence: String,
    /// What has been done toward the goal so far.
    #[serde(default)]
    pub completed: String,
    /// What is left to do.
    #[serde(default)]
    pub remaining: String,
    /// What was checked, what passed, what failed, what is unknown.
    #[serde(default)]
    pub verification: String,
    /// What the person (or someone else) has to do.
    #[serde(default)]
    pub request: String,
    /// What has to be true before the work can go on.
    #[serde(default)]
    pub resume_condition: String,
}

/// What the model reported about the goal with the `update_goal` tool.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GoalReport {
    /// It believes every requirement is met; `evidence` says how it knows.
    Complete {
        /// What shows that the goal is met.
        evidence: String,
    },
    /// It cannot go on without outside help.
    Blocked(BlockerReport),
}

fn default_blocked_after() -> u32 {
    BLOCKED_AFTER
}

/// A standing goal and how far the session has got with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Goal {
    /// Names this goal, unlike any goal set before it in the session.
    pub id: String,
    /// What the person asked for, as they wrote it.
    pub objective: String,
    /// Where it stands.
    pub status: GoalStatus,
    /// The command that decides whether it is done, if the person set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<GoalCheck>,
    /// The last result of the check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<CheckResult>,
    /// Goal turns taken since it was set or last resumed.
    pub turns_used: u32,
    /// Goal turns it may take before it stops as out of turns; `null` (`None`)
    /// when it has no limit. Always present in a record: a record without
    /// the field is damaged, not unlimited.
    #[serde(deserialize_with = "Option::deserialize")]
    pub max_turns: Option<u32>,
    /// Completed because its check passed, not on the model's word.
    #[serde(default)]
    pub verified: bool,
    /// Why it is blocked, when it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker: Option<BlockerReport>,
    /// Why it stopped or what changed last, for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Consecutive goal turns that reported the blocker in
    /// [`Goal::blocker_key`].
    #[serde(default)]
    pub blocked_turns: u32,
    /// The policy's one parameter: consecutive turns with the same blocker
    /// that block the goal (at least 1; a smaller value acts as 1). A record
    /// without the field is a session goal's, [`BLOCKED_AFTER`].
    #[serde(default = "default_blocked_after")]
    pub blocked_after: u32,
    /// The normalised blocker the consecutive reports were about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_key: Option<String>,
    /// Consecutive goal turns that took no action at all.
    #[serde(default)]
    pub idle_turns: u32,
}

impl Goal {
    /// A goal the session starts working toward now.
    #[must_use]
    pub fn new(
        id: String,
        objective: String,
        max_turns: Option<u32>,
        check: Option<GoalCheck>,
    ) -> Self {
        Self {
            id,
            objective,
            status: GoalStatus::Active,
            check,
            last_check: None,
            turns_used: 0,
            max_turns,
            verified: false,
            blocker: None,
            reason: None,
            blocked_turns: 0,
            blocked_after: BLOCKED_AFTER,
            blocker_key: None,
            idle_turns: 0,
        }
    }

    /// The goal with another `blocked_after` (see [`STEP_BLOCKED_AFTER`]).
    #[must_use]
    pub fn with_blocked_after(mut self, blocked_after: u32) -> Self {
        self.blocked_after = blocked_after.max(1);
        self
    }

    /// Goal turns left before it runs out; `None` when it has no limit.
    #[must_use]
    pub fn turns_left(&self) -> Option<u32> {
        self.max_turns
            .map(|max| max.saturating_sub(self.turns_used))
    }

    /// The turn budget in words: "20 turns" or "no turn limit".
    #[must_use]
    pub fn budget_label(&self) -> String {
        match self.max_turns {
            Some(max) => format!("{max} turns"),
            None => "no turn limit".to_string(),
        }
    }

    /// The turn about to be taken against the budget: "turn 3 of 20" or
    /// "turn 3, no turn limit". `turn` counts from 1.
    #[must_use]
    pub fn turn_label(&self, turn: u32) -> String {
        match self.max_turns {
            Some(max) => format!("turn {turn} of {max}"),
            None => format!("turn {turn}, no turn limit"),
        }
    }
}

/// What a person asks of the session's goal.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GoalCommand {
    /// Work toward `objective` from now on, replacing any goal there was.
    Set {
        /// What to achieve.
        objective: String,
        /// The goal turns it gets; [`DEFAULT_MAX_TURNS`] when absent, and
        /// none to run out of when [`TurnBudget::Unlimited`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_turns: Option<TurnBudget>,
        /// The command that decides it, if completion is not to rest on the
        /// model's report.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<GoalCheck>,
    },
    /// Stop taking further goal turns; the turn running finishes.
    Pause,
    /// Continue a paused, blocked or out-of-turns goal, with a fresh budget.
    Resume,
    /// Drop the goal.
    Clear,
    /// Decide completion with this command from now on, or (`None`) on the
    /// model's report again.
    Check {
        /// The command, or `None` to remove it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        check: Option<GoalCheck>,
    },
    /// Put back the goal a surface kept for this session, in a session it is
    /// opening again. A goal that was active comes back paused: the work it
    /// was doing may or may not have taken effect, so nothing is run again
    /// until the person says so.
    Restore {
        /// The goal as it was kept.
        goal: Box<Goal>,
    },
}

/// How a session's goal changed, for the surfaces: sent when a goal is set,
/// changes status, takes a turn, is checked or is cleared, and in answer to
/// every goal command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalUpdate {
    /// The goal now; `None` when the session has none.
    pub goal: Option<Goal>,
    /// What happened, in a sentence, for the person.
    pub note: String,
}

/// `text` cut to at most `max` characters, at a character boundary, marked
/// when it was cut. Used to bound everything a model or a command puts in a
/// goal, which travels in every event about it.
#[must_use]
pub fn bounded(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        None => text.to_string(),
        Some((end, _)) => format!("{}...", &text[..end]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_goal_round_trips_and_older_records_without_counters_still_read() {
        let goal = Goal::new("goal-1".into(), "fix the tests".into(), Some(20), None);
        let text = serde_json::to_string(&goal).unwrap();
        assert_eq!(serde_json::from_str::<Goal>(&text).unwrap(), goal);
        let minimal =
            r#"{"id":"goal-1","objective":"x","status":"paused","turns_used":2,"max_turns":20}"#;
        let read: Goal = serde_json::from_str(minimal).unwrap();
        assert_eq!(read.status, GoalStatus::Paused);
        assert_eq!(read.idle_turns, 0);
        assert_eq!(
            read.blocked_after, BLOCKED_AFTER,
            "a session goal's, when absent"
        );
    }

    #[test]
    fn an_unlimited_goal_is_null_on_the_wire_and_a_saved_number_still_loads() {
        let goal = Goal::new("goal-1".into(), "x".into(), None, None);
        let json = serde_json::to_value(&goal).unwrap();
        assert_eq!(json["max_turns"], serde_json::Value::Null);
        assert_eq!(serde_json::from_value::<Goal>(json).unwrap(), goal);

        let saved =
            r#"{"id":"goal-1","objective":"x","status":"active","turns_used":2,"max_turns":20}"#;
        assert_eq!(
            serde_json::from_str::<Goal>(saved).unwrap().max_turns,
            Some(20)
        );
        // A record that lost the field is damaged, not unlimited.
        let damaged = r#"{"id":"goal-1","objective":"x","status":"active","turns_used":2}"#;
        assert!(serde_json::from_str::<Goal>(damaged).is_err());
    }

    #[test]
    fn an_unlimited_goal_never_runs_out_and_says_so() {
        let mut goal = Goal::new("goal-1".into(), "x".into(), None, None);
        goal.turns_used = 100_000;
        assert_eq!(goal.turns_left(), None);
        assert_eq!(goal.budget_label(), "no turn limit");
        let limited = Goal::new("goal-1".into(), "x".into(), Some(20), None);
        assert_eq!(limited.turns_left(), Some(20));
        assert_eq!(limited.budget_label(), "20 turns");
    }

    #[test]
    fn a_turn_budget_is_a_positive_number_or_the_word_unlimited_in_any_case() {
        assert_eq!("12".parse(), Ok(TurnBudget::Limited(12)));
        assert_eq!("unlimited".parse(), Ok(TurnBudget::Unlimited));
        assert_eq!("UnLimited".parse(), Ok(TurnBudget::Unlimited));
        for bad in ["0", "-1", "", "forever", "1.5"] {
            assert!(bad.parse::<TurnBudget>().is_err(), "{bad}");
        }
        let set: GoalCommand =
            serde_json::from_str(r#"{"action":"set","objective":"x","max_turns":"unlimited"}"#)
                .unwrap();
        assert_eq!(
            set,
            GoalCommand::Set {
                objective: "x".into(),
                max_turns: Some(TurnBudget::Unlimited),
                check: None
            }
        );
        let numbered: GoalCommand =
            serde_json::from_str(r#"{"action":"set","objective":"x","max_turns":7}"#).unwrap();
        assert!(matches!(
            numbered,
            GoalCommand::Set {
                max_turns: Some(TurnBudget::Limited(7)),
                ..
            }
        ));
    }

    #[test]
    fn only_a_stopped_goal_short_of_done_can_be_resumed() {
        assert!(GoalStatus::Paused.is_resumable());
        assert!(GoalStatus::Blocked.is_resumable());
        assert!(GoalStatus::BudgetExhausted.is_resumable());
        assert!(!GoalStatus::Active.is_resumable());
        assert!(!GoalStatus::Completed.is_resumable());
    }

    #[test]
    fn bounded_cuts_at_a_character_and_marks_the_cut() {
        assert_eq!(bounded("abc", 5), "abc");
        assert_eq!(bounded("ååååå", 2), "åå...");
    }
}
