// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for steering long-running agent
// workflows from anywhere without ever doing the same thing twice, for its
// clients. If your team needs expertise in idempotent, stale-safe control of
// agent runs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Loop commands (SL-SPEC-002 PRO-1, PRO-4): what a server asks of the loop
//! of a conversation that runs on a host. Sent as
//! [`ControlCommand::LoopCommand`](crate::ControlCommand::LoopCommand), only
//! to a host that says [`LOOPS_CAPABILITY`].
//!
//! Every command carries a `request_id` the sender chose and the state it was
//! made against (`against`: the run, the revision digest, the step execution
//! and attempt). A request id the host already handled has no second effect.
//! A command whose state is not the current one is refused with the current
//! state. Each outcome is a `command_accepted` or `command_refused` journal
//! entry naming the request id and the state.
//!
//! ```json
//! {"type":"loop_command","session_id":"<uuid>","request_id":"r1",
//!  "against":{"run":"<run id>"},"action":"pause"}
//! ```

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// The state a loop command is made against, and the state a host names
/// when it accepts or refuses one.
pub use sven_journal::CommandState as LoopState;

/// What a host that takes loop commands (revision 1: the actions of
/// [`LoopAction`]) adds to its capabilities.
pub const LOOPS_CAPABILITY: &str = "loops";

/// One loop command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopCommand {
    /// The conversation whose loop it is.
    pub session_id: Uuid,
    /// Chosen by the sender: the same id again has no second effect.
    pub request_id: String,
    /// The state the sender saw when it made the command. Which fields an
    /// action needs is [`LoopAction::needs`].
    #[serde(default)]
    pub against: LoopState,
    #[serde(flatten)]
    pub action: LoopAction,
}

/// What a loop command asks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LoopAction {
    /// Start a run of a revision: `revision` is its text (a harness document,
    /// or a package with `document` and `imports`), `digest` the revision
    /// digest the sender computed for it (`harness_edit::revision_digest`).
    /// The host compiles it and refuses one that does not compile or whose
    /// digest differs. A sender that cannot compute the digest leaves it out:
    /// the host answers the digest it computed in the accepted outcome's
    /// `state`, and later commands name that one. The run's entries go to `thread` of the
    /// conversation's journal.
    Start {
        revision: String,
        #[serde(default)]
        digest: Option<String>,
        #[serde(default)]
        inputs: Value,
        #[serde(default = "main_thread")]
        thread: String,
    },
    /// Stop the run where it next rests, keeping its checkpoint; the step it
    /// interrupted runs again from its start on resume.
    Pause,
    /// Continue a paused run from its checkpoint.
    Resume,
    /// End the run as cancelled.
    Cancel,
    /// Apply edit operations (`harness_edit::EditOp`, as JSON) to the
    /// revision the host holds for the loop. A run of an earlier revision
    /// that has not ended stops at its next safe boundary and ends
    /// superseded; a run of the edited revision continues it, carrying over
    /// the tasks whose definition and reads did not change (SL-SPEC-002
    /// RUN-3). An edit that changes a task the run started is refused, with
    /// the paths (RUN-4, RUN-5).
    Edit { ops: Vec<Value> },
    /// A person's message to the step execution and attempt `against`
    /// names, taken at its next model turn.
    Steer { text: String },
    /// A person's verdict at the person gate `gate` the run waits at:
    /// accept, reject with findings, or block. `by` names who answered.
    AnswerGate {
        gate: String,
        verdict: sven_vocab::PersonVerdict,
        #[serde(default)]
        findings: String,
        #[serde(default)]
        by: Option<String>,
        /// Comments on the gate's subject, each on a place in it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        comments: Vec<sven_vocab::ReviewComment>,
        /// The version of the subject judged: refused when the gate now
        /// reviews another one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<String>,
    },
    /// A person's control of the goal of the step execution and attempt
    /// `against` names: change its objective (`objective`), clear it, or
    /// mark it met so the loop goes on. Recorded as the decision of `by`.
    Goal {
        control: GoalChange,
        #[serde(default)]
        objective: Option<String>,
        #[serde(default)]
        by: Option<String>,
    },
    /// A person's decision on a task the run waits at because an outside
    /// effect it declared was interrupted and may or may not have happened:
    /// `done` (it happened, go on after it), `redo` (run it again) or
    /// `skip` (it did not happen and is not wanted). `by` names the person
    /// when the sender knows them.
    Resolve {
        task: String,
        decision: sven_vocab::Resolution,
        #[serde(default)]
        by: Option<String>,
    },
    /// An action a later release adds: refused, recorded as refused.
    #[serde(other)]
    Unknown,
}

/// What a [`LoopAction::Goal`] does to the goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalChange {
    Change,
    Clear,
    Met,
}

impl GoalChange {
    /// The control a run takes, with the objective a change names.
    ///
    /// # Errors
    ///
    /// A change without a non-blank objective.
    pub fn to_control(self, objective: Option<&str>) -> Result<sven_vocab::GoalControl, String> {
        Ok(match self {
            Self::Change => sven_vocab::GoalControl::Change {
                objective: objective
                    .map(str::trim)
                    .filter(|o| !o.is_empty())
                    .ok_or("a goal change names its objective")?
                    .to_string(),
            },
            Self::Clear => sven_vocab::GoalControl::Clear,
            Self::Met => sven_vocab::GoalControl::Met,
        })
    }
}

fn main_thread() -> String {
    sven_journal::MAIN_THREAD.to_string()
}

impl LoopAction {
    /// The action as the journal names its command (`loop.<action>`).
    #[must_use]
    pub fn command(&self) -> &'static str {
        match self {
            Self::Start { .. } => "loop.start",
            Self::Pause => "loop.pause",
            Self::Resume => "loop.resume",
            Self::Cancel => "loop.cancel",
            Self::Edit { .. } => "loop.edit",
            Self::Steer { .. } => "loop.steer",
            Self::AnswerGate { .. } => "loop.answer_gate",
            Self::Goal { .. } => "loop.goal",
            Self::Resolve { .. } => "loop.resolve",
            Self::Unknown => "loop.unknown",
        }
    }

    /// The fields of `against` the action must name: a command that changes
    /// a run names the run (a gate answer too: the gate it answers is the one
    /// the run waits at), an edit the revision, a steer or a goal control the
    /// step execution and attempt too.
    #[must_use]
    pub fn needs(&self) -> &'static [&'static str] {
        match self {
            Self::Start { .. } | Self::Unknown => &[],
            Self::Pause | Self::Resume | Self::Cancel | Self::AnswerGate { .. } => &["run"],
            // A decision on an interrupted task names the step the run waits
            // at (and its item), so it never lands on another one; the attempt
            // is not known again after a restart, and only one waits.
            Self::Resolve { .. } => &["run", "step"],
            Self::Edit { .. } => &["revision_digest"],
            Self::Steer { .. } | Self::Goal { .. } => &["run", "step", "attempt"],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ControlCommand;

    const SESSION: &str = "6f1c1d1e-6c1a-4d43-9a43-6f2a9d3b2a10";

    fn parsed(json: &str) -> LoopCommand {
        match serde_json::from_str::<ControlCommand>(json).unwrap() {
            ControlCommand::LoopCommand(command) => command,
            other => panic!("expected a loop command, got {other:?}"),
        }
    }

    /// The literals a server sends; held to them, not to what this crate
    /// writes.
    #[test]
    fn loop_commands_parse_as_a_server_sends_them() {
        let start = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r1","against":{{}},
            "action":"start","revision":"api_version: \"2\"","digest":"d1","inputs":{{"topic":"x"}}}}"#
        ));
        assert_eq!(start.request_id, "r1");
        let LoopAction::Start { thread, inputs, .. } = &start.action else {
            panic!("{start:?}");
        };
        assert_eq!(thread, "main", "a run goes to the main thread unless named");
        assert_eq!(inputs["topic"], "x");

        let steer = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r2",
            "against":{{"run":"run-1","revision_digest":"d1","step":"implement","attempt":2}},
            "action":"steer","text":"use the lexer"}}"#
        ));
        assert_eq!(steer.against.attempt, Some(2));
        assert_eq!(steer.action.needs(), ["run", "step", "attempt"]);

        let edit = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r3",
            "against":{{"revision_digest":"d1"}},"action":"edit",
            "ops":[{{"op":"set","path":"tasks.ask.task","value":"Say hi."}}]}}"#
        ));
        assert!(matches!(&edit.action, LoopAction::Edit { ops } if ops.len() == 1));

        let pause = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r4","against":{{"run":"run-1"}},"action":"pause"}}"#
        ));
        let resolve = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r6","against":{{"run":"run-1"}},
            "action":"resolve","task":"deploy","decision":"redo","by":"ada"}}"#
        ));
        assert_eq!(resolve.action.needs(), ["run", "step"]);
        assert!(matches!(
            &resolve.action,
            LoopAction::Resolve {
                decision: sven_vocab::Resolution::Redo,
                ..
            }
        ));
        assert_eq!(pause.action, LoopAction::Pause);
        assert_eq!(pause.action.command(), "loop.pause");
    }

    /// A person's answer at a gate and a person's control of the running
    /// step's goal, as a server sends them.
    #[test]
    fn gate_answers_and_goal_controls_parse_as_a_server_sends_them() {
        let answer = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r6",
            "against":{{"run":"run-1"}},"action":"answer_gate","gate":"review",
            "verdict":"reject","findings":"the plan skips tests","by":"ana"}}"#
        ));
        assert_eq!(
            answer.action,
            LoopAction::AnswerGate {
                gate: "review".into(),
                verdict: sven_vocab::PersonVerdict::Reject,
                findings: "the plan skips tests".into(),
                by: Some("ana".into()),
                comments: Vec::new(),
                subject: None,
            }
        );
        assert_eq!(answer.action.command(), "loop.answer_gate");
        assert_eq!(answer.action.needs(), ["run"]);

        let met = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r7",
            "against":{{"run":"run-1","step":"work","attempt":1}},"action":"goal","control":"met"}}"#
        ));
        assert_eq!(
            met.action,
            LoopAction::Goal {
                control: GoalChange::Met,
                objective: None,
                by: None,
            }
        );
        assert_eq!(met.action.needs(), ["run", "step", "attempt"]);
        let changed = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r8",
            "against":{{"run":"run-1","step":"work","attempt":1}},"action":"goal",
            "control":"change","objective":"ship it with a test","by":"ana"}}"#
        ));
        let LoopAction::Goal {
            control, objective, ..
        } = &changed.action
        else {
            panic!("{changed:?}");
        };
        assert_eq!(
            control.to_control(objective.as_deref()),
            Ok(sven_vocab::GoalControl::Change {
                objective: "ship it with a test".into()
            })
        );
        assert!(
            GoalChange::Change.to_control(None).is_err(),
            "a change names its objective"
        );
    }

    /// An action of a later release still parses, so the host can record it
    /// as refused instead of dropping the command unseen.
    #[test]
    fn an_action_of_a_later_release_reads_as_unknown() {
        let later = parsed(&format!(
            r#"{{"type":"loop_command","session_id":"{SESSION}","request_id":"r5","action":"rewind","to":3}}"#
        ));
        assert_eq!(later.action, LoopAction::Unknown);
        assert_eq!(later.against, LoopState::default());
    }
}
