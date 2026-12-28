// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Structured harness lifecycle events.
//!
//! [`HarnessEvent`] is one harness run's progress as typed payloads, carried
//! on the unified [`SessionEvent`](crate::SessionEvent) stream next to the model and tool events
//! rather than in a second log. It answers the questions a run's aftermath
//! poses - why did the harness take that branch, which step cost the extra
//! model call, did the retry change anything - from the same records the run
//! itself persists, so a live view and a replayed trace describe the run
//! identically.
//!
//! Swedish Embedded AB implements embeddable agent runtimes for its clients.
//! If your team needs expertise in building high-throughput services on top
//! of agent state machines then you can procure our services by sending an
//! email to info@swedishembedded.com.

use serde_json::Value;

/// One harness run's lifecycle, as the run itself records it.
///
/// The run-scoped fields (plan and bundle digests, the inputs) travel with
/// [`SessionEvent::Harness`](crate::SessionEvent::Harness) together with the run id that links the run's
/// events across a suspend and a resume; each variant carries what belongs
/// A file a finished task handed its host.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PublishedFile {
    /// The file's workspace-relative path.
    pub path: String,
    /// The digest of the path and the file's bytes, as the harness's digest
    /// tool computes it.
    pub digest: String,
}

/// to that one event.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum HarnessEvent {
    /// The run started. Emitted once, before the first step.
    Started {
        /// The plan's content digest - which program is running.
        plan_digest: String,
        /// The bundle's content digest, when the harness is a package with imports.
        bundle_digest: Option<String>,
        /// The inputs' digest - what the run was started with.
        input_digest: String,
    },
    /// A step began executing.
    StepStarted {
        /// The step that began.
        step: String,
        /// The step's primitive, in words (`predict`, `gate`, ...).
        primitive: String,
    },
    /// A step's result was stored.
    StepCompleted {
        /// The step that completed.
        step: String,
        /// The operation's call id, when the step called a tool.
        call_id: Option<String>,
        /// Milliseconds between this record and the previous one being
        /// observed - approximately what the step cost. Zero when the run
        /// was observed in a burst (at a resume, or when it ended).
        duration_ms: u64,
    },
    /// A `branch` step chose its successor.
    BranchSelected {
        /// The branch step.
        step: String,
        /// The condition's result.
        condition: bool,
        /// The step it selected.
        selected: String,
    },
    /// A `delegate` step started a child run.
    ChildStarted {
        /// The delegate step that started it.
        step: String,
        /// The child's machine id.
        child: String,
    },
    /// A child run of a delegate step completed.
    ChildCompleted {
        /// The parent step whose child completed.
        step: String,
        /// The child's machine id.
        child: String,
        /// Whether the child reported success.
        ok: bool,
    },
    /// A `verify` step settled its verdict.
    Verified {
        /// The verifier's identity (its kind, or its name when it carries
        /// one).
        verifier: String,
        /// Whether the verdict passed.
        ok: bool,
    },
    /// An `iterate` step froze its collection.
    IterationStarted {
        /// The iterate step.
        step: String,
        /// How many items the collection holds.
        total: u64,
    },
    /// An `iterate` step started the body for an item (or a pass of an
    /// `until`, named by its number).
    ItemStarted {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
        /// How many times this item's body has been started, from 1.
        attempt: u64,
    },
    /// An item's body finished with every check passed.
    ItemCompleted {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
    },
    /// A finished task handed its files to the host, each with its digest.
    /// The host checkpoints here: everything before it is done.
    Published {
        /// The publish step.
        step: String,
        /// The task whose files these are.
        task: String,
        /// Each file's workspace-relative path and digest, in the order the
        /// task names them.
        files: Vec<PublishedFile>,
    },
    /// An agent asked to set a run variable.
    VariableSet {
        /// The agent step.
        step: String,
        /// The variable.
        name: String,
        /// Whether the value was stored.
        stored: bool,
        /// The answer the agent was given.
        answer: String,
        /// The start of the value it sent (at most 400 characters).
        preview: String,
    },
    /// An item's body failed for good in a loop with `on_item_failure`.
    ItemFailed {
        /// The iterate step.
        step: String,
        /// The item's id.
        item: String,
        /// The item's index in the frozen collection, from 0.
        index: u64,
        /// Why it failed.
        reason: String,
    },
    /// A resumed `for_each` with `reconcile: refresh` read its collection
    /// again and merged it by item id.
    ItemsReconciled {
        /// The iterate step.
        step: String,
        /// Items that stayed as they were.
        kept: u64,
        /// Completed items whose content changed and are pending again.
        invalidated: u64,
        /// Items the refreshed collection added.
        added: u64,
        /// Items the refreshed collection no longer holds.
        removed: u64,
    },
    /// A resumed loop found that the files some completed items cover had
    /// changed, and made those items pending again.
    ItemsInvalidated {
        /// The iterate step.
        step: String,
        /// The ids of the items.
        items: Vec<String>,
    },
    /// A model turn was asked again, with the reason and the attempt (1 is
    /// the first retry).
    TurnRetried {
        /// The step whose turn it was.
        step: String,
        /// Why: `empty_reply`.
        reason: String,
        /// Which retry this is.
        attempt: u64,
    },
    /// A `gate` step judged its command's report.
    GateEvaluated {
        /// The gate step.
        step: String,
        /// Whether the gate passed.
        passed: bool,
        /// `passed`, `failed` (non-zero exit), `timeout` or `exec_error`.
        kind: String,
        /// The command's exit status, when it had one.
        exit_code: Option<i64>,
    },
    /// A declared budget was exhausted and the run was suspended on it.
    BudgetExhausted {
        /// Which budget (`output_tokens`, `steps`, `model_turns`,
        /// `tool_calls`).
        budget: String,
        /// What had been consumed when the bound fired.
        consumed: u64,
        /// The bound itself.
        limit: u64,
    },
    /// The run failed. A program error (an unknown step, a template over a
    /// missing fact) and a resource failure (a budget) both land here, with
    /// `code` saying which; a model-output error arrives as the step
    /// failure that a `fail` step then reports.
    Failed {
        /// The step that was in flight.
        step: String,
        /// The failure code.
        code: String,
        /// The failure message.
        message: String,
        /// The in-flight operation's id, when the failure belongs to one.
        operation: Option<String>,
    },
    /// The run reached its terminal outcome.
    Completed {
        /// The resolved outcome value.
        outcome: Value,
    },
    /// The goal of an agent step changed: it was set, took a turn, was
    /// checked, or a person changed, cleared or met it, or the agent gave up.
    Goal {
        /// The agent step whose goal it is.
        step: String,
        /// `set`, `turn`, `checked`, `changed`, `cleared`, `met` or
        /// `given_up`.
        change: String,
        /// The goal as it stands after the change.
        goal: Box<crate::goal::Goal>,
        /// The person who decided it, for a person's change.
        by: Option<String>,
    },
    /// The run waits for a person's verdict at a person gate: what to show
    /// them. Nothing is in flight until the answer arrives.
    PersonAsked {
        /// The gate step.
        step: String,
        /// The gate's name, which the answer names.
        gate: String,
        /// What the person is asked to judge, resolved.
        instructions: String,
        /// What they are pointed at (paths, references), resolved.
        evidence: Vec<String>,
        /// The role that decides, when the gate names one. The engine does
        /// not enforce it: a host routes the question by it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What is reviewed, resolved, when the gate names it: an answer
        /// names the version it judged ([`PersonAnswer::subject`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<ReviewSubject>,
    },
    /// A person answered a person gate.
    PersonAnswered {
        /// The gate step.
        step: String,
        /// The gate's name.
        gate: String,
        /// `accept`, `reject` or `block`.
        verdict: PersonVerdict,
        /// What they found.
        findings: String,
        /// Who answered, when the host said.
        by: Option<String>,
        /// Their comments, each on a place in the subject when it has one.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        comments: Vec<ReviewComment>,
    },
    /// The run continues a superseded run of an earlier revision: the tasks
    /// it carried over, by definition digest (SL-SPEC-002 RUN-3).
    Continued {
        /// The run it continues.
        from_run: String,
        /// The tasks carried over.
        carried: Vec<CarriedTask>,
    },
    /// The walk reached a task the run carried over and went on after it
    /// without running it.
    TaskCarried {
        /// The task's entry step.
        step: String,
        /// The task.
        task: String,
    },
    /// The run's loop changed: it stopped between tasks and ended
    /// superseded, to be continued by a run of the new revision.
    Superseded {
        /// The step it stopped before.
        step: String,
    },
    /// A task with an effect outside the machine was interrupted: whether
    /// the effect happened is not known, so the run waits for a person to
    /// decide ([`Resolution`]) and does not run it again by itself.
    Uncertain {
        /// The step the task was interrupted at.
        step: String,
        /// The task.
        task: String,
    },
    /// A person decided what an uncertain task did.
    UncertainResolved {
        /// The step the run waited at.
        step: String,
        /// The task.
        task: String,
        /// `done`, `redo` or `skip`.
        decision: Resolution,
        /// Who decided, when the host said.
        by: Option<String>,
    },
    /// A message step's verdict was taken (SL-SPEC-014 VRD-6): the model's
    /// `report` call or its answer to the verdict turn.
    Verdict {
        /// The step's task.
        step: String,
        /// The item of a loop it ran for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        /// Which attempt of the step.
        attempt: u64,
        /// `call` or `turn`.
        form: String,
        /// The verdict.
        verdict: crate::loop_calls::Verdict,
    },
    /// A field got a value from the model (FLD-13).
    Filled {
        /// The field.
        name: String,
        /// Who gave the value.
        source: crate::loop_plan::ValueSource,
        /// The model's one line of where it found it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_at: Option<String>,
        /// The step that was running.
        step: String,
        /// The start of the value (at most 400 characters).
        preview: String,
    },
    /// A step cannot go on without a person: the run rests (BLK-1).
    Blocked {
        /// The step.
        step: String,
        /// The authored task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// The item of a loop the step ran for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        /// Which attempt of the step.
        attempt: u64,
        /// Why, in one sentence.
        reason: String,
        /// What shows it: the failing output, or the last answer (at most
        /// 2000 characters).
        #[serde(default, skip_serializing_if = "String::is_empty")]
        evidence: String,
        /// The fields the model could not find.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<String>,
    },
    /// A person decided what a Blocked step does.
    Unblocked {
        /// The authored task.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        /// `redo`, `done` or `skip`.
        decision: Resolution,
        /// Who decided, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// The loop rested at a boundary because a person paused it.
    Paused {
        /// The step it rests at.
        step: String,
    },
    /// A person resumed a paused loop.
    Resumed {
        /// The step it goes on at.
        step: String,
    },
    /// An event a later release adds: read, so the record it is in stays
    /// readable, and otherwise ignored.
    #[serde(other)]
    Unknown,
}

/// The name of the internal signal that carries a [`GoalControl`] to a run
/// (`Event::Internal(Custom { name: GOAL_CONTROL_SIGNAL, payload })`, the
/// payload `{task, control, by}`), sent through the run's steering channel.
pub const GOAL_CONTROL_SIGNAL: &str = "harness.goal_control";

/// What a person does to the goal of the step that runs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GoalControl {
    /// Work toward this objective from now on.
    Change {
        /// The new objective.
        objective: String,
    },
    /// Drop the goal: the step ends as a plain agent step does.
    Clear,
    /// The goal is met, on the person's word: the step completes and the
    /// run goes on.
    Met,
}

/// The name of the internal signal that carries a [`PersonAnswer`] to a run
/// (`Event::Internal(Custom { name: PERSON_ANSWER_SIGNAL, payload })`, the
/// payload `{gate, answer}`), sent through the run's steering channel.
pub const PERSON_ANSWER_SIGNAL: &str = "harness.person_answer";

/// A person's verdict at a person gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonVerdict {
    /// The work passes the gate.
    Accept,
    /// It does not pass; the findings say why, and the task's repair turns
    /// read them.
    Reject,
    /// The run must not go on.
    Block,
}

impl PersonVerdict {
    /// The verdict as it is written.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Reject => "reject",
            Self::Block => "block",
        }
    }
}

/// The name of the internal signal that tells a run its loop changed
/// (payload `{}`): it ends superseded at the next step between tasks.
pub const SUPERSEDE_SIGNAL: &str = "harness.supersede";

/// A task a continuation carried over from the run it continues.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CarriedTask {
    /// The task.
    pub task: String,
    /// Its definition digest, the same in both revisions.
    pub digest: String,
}

/// The name of the internal signal that resolves an uncertain task
/// (`Event::Internal(Custom { name: RESOLVE_SIGNAL, payload })`, the payload
/// `{task, decision, by}`), sent through the run's steering channel.
pub const RESOLVE_SIGNAL: &str = "harness.resolve";

/// The name of the internal signal a host sends a resumed run whose task
/// with an outside effect was interrupted (payload `{task}`): the run marks
/// it uncertain and waits for a person.
pub const UNCERTAIN_SIGNAL: &str = "harness.uncertain";

/// A person's decision on an uncertain task (SL-SPEC-002 RUN-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    /// The effect happened: the run goes on after the task.
    Done,
    /// Run the task again, as a new attempt.
    Redo,
    /// The effect did not happen and is not wanted: the run goes on after
    /// the task without it.
    Skip,
}

impl Resolution {
    /// The decision as it is written.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Redo => "redo",
            Self::Skip => "skip",
        }
    }
}

/// A person's answer at a person gate.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PersonAnswer {
    /// What they decided.
    pub verdict: PersonVerdict,
    /// What they found: why a rejection or a block, notes on an acceptance.
    #[serde(default)]
    pub findings: String,
    /// Who answered, as the host knows them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Comments on the subject, each on a place in it when it has one; the
    /// task's repair reads them with the findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<ReviewComment>,
    /// The version of the subject judged (its `of`). An answer for a version
    /// other than the one asked changes nothing: a changed subject cancels a
    /// decision on the earlier one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// What a person gate reviews (SL-SPEC-004 REV-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    /// Code changes: a revision range or the changed paths.
    Changes,
    /// A published artifact version.
    Artifact,
    /// Anything else a person checks: a physical item, with its evidence.
    Item,
}

/// The subject of a review, resolved when the gate is asked.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewSubject {
    pub kind: SubjectKind,
    /// Which one: the range, the version, the description.
    pub of: String,
}

/// A comment of a review, optionally on a place in the subject.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReviewComment {
    /// The file it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The first and last line it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<[u32; 2]>,
    pub text: String,
}

impl ReviewComment {
    /// The comment as one line a model reads: `path:3-4: text`.
    #[must_use]
    pub fn line(&self) -> String {
        match (&self.path, self.lines) {
            (Some(path), Some([a, b])) if a == b => format!("{path}:{a}: {}", self.text),
            (Some(path), Some([a, b])) => format!("{path}:{a}-{b}: {}", self.text),
            (Some(path), None) => format!("{path}: {}", self.text),
            (None, _) => self.text.clone(),
        }
    }
}

impl std::fmt::Display for HarnessEvent {
    /// The event in one human-readable line — the form the CLI runner
    /// traces on stderr and any log line takes. Identifiers are
    /// abbreviated to their first eight characters.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn short(id: &str) -> &str {
            id.get(..8).unwrap_or(id)
        }
        match self {
            Self::Started {
                plan_digest,
                bundle_digest,
                input_digest,
            } => match bundle_digest {
                Some(bundle) => write!(
                    f,
                    "started (plan {}, bundle {}, inputs {})",
                    short(plan_digest),
                    short(bundle),
                    short(input_digest)
                ),
                None => write!(
                    f,
                    "started (plan {}, inputs {})",
                    short(plan_digest),
                    short(input_digest)
                ),
            },
            Self::StepStarted { step, primitive } => {
                write!(f, "step `{step}` ({primitive}) started")
            }
            Self::StepCompleted {
                step,
                call_id,
                duration_ms,
            } => match call_id {
                Some(call_id) => write!(
                    f,
                    "step `{step}` completed (call {}, {duration_ms} ms)",
                    short(call_id)
                ),
                None => write!(f, "step `{step}` completed ({duration_ms} ms)"),
            },
            Self::BranchSelected {
                step,
                condition,
                selected,
            } => write!(
                f,
                "step `{step}` chose `{selected}` (condition {condition})"
            ),
            Self::ChildStarted { step, child } => {
                write!(f, "child {} started for step `{step}`", short(child))
            }
            Self::ChildCompleted { step, child, ok } => write!(
                f,
                "child {} completed for step `{step}` (ok: {ok})",
                short(child)
            ),
            Self::Verified { verifier, ok } => {
                write!(
                    f,
                    "verifier {verifier} {}",
                    if *ok { "passed" } else { "did not pass" }
                )
            }
            Self::IterationStarted { step, total } => {
                write!(f, "loop `{step}` froze {total} item(s)")
            }
            Self::ItemStarted {
                step,
                item,
                index,
                attempt,
            } => write!(
                f,
                "loop `{step}` started item `{item}` (#{index}, start {attempt})"
            ),
            Self::Published { task, files, .. } => {
                write!(f, "task `{task}` published {} file(s)", files.len())
            }
            Self::ItemCompleted { step, item, index } => {
                write!(f, "loop `{step}` completed item `{item}` (#{index})")
            }
            Self::ItemFailed {
                step,
                item,
                index,
                reason,
            } => write!(f, "loop `{step}` failed item `{item}` (#{index}): {reason}"),
            Self::VariableSet { step, answer, .. } => write!(f, "step `{step}`: {answer}"),
            Self::TurnRetried {
                step,
                reason,
                attempt,
            } => write!(f, "step `{step}` asked its model turn again ({reason}, retry {attempt})"),
            Self::ItemsInvalidated { step, items } => write!(
                f,
                "loop `{step}` found changed files and made {} item(s) pending again: {}",
                items.len(),
                items.join(", ")
            ),
            Self::ItemsReconciled {
                step,
                kept,
                invalidated,
                added,
                removed,
            } => write!(
                f,
                "loop `{step}` reconciled its collection: {kept} kept, {invalidated} invalidated, {added} added, {removed} removed"
            ),
            Self::GateEvaluated {
                step,
                passed,
                kind,
                exit_code,
            } => match exit_code {
                Some(code) => write!(
                    f,
                    "gate `{step}` {} ({kind}, exit {code})",
                    if *passed { "passed" } else { "failed" }
                ),
                None => write!(
                    f,
                    "gate `{step}` {} ({kind})",
                    if *passed { "passed" } else { "failed" }
                ),
            },
            Self::BudgetExhausted {
                budget,
                consumed,
                limit,
            } => write!(f, "budget {budget} exhausted: {consumed}/{limit}"),
            Self::Failed {
                step,
                code,
                message,
                operation,
            } => match operation {
                Some(operation) => write!(
                    f,
                    "failed at step `{step}` ({code}, operation {}): {message}",
                    short(operation)
                ),
                None => write!(f, "failed at step `{step}` ({code}): {message}"),
            },
            Self::Completed { outcome } => write!(f, "completed: {outcome}"),
            Self::PersonAsked { gate, .. } => write!(f, "gate `{gate}` waits for a person"),
            Self::Goal {
                step, change, by, ..
            } => match by {
                Some(by) => write!(f, "step `{step}`: goal {change} by {by}"),
                None => write!(f, "step `{step}`: goal {change}"),
            },
            Self::Continued { from_run, carried } => write!(
                f,
                "continues run {} ({} tasks carried)",
                short(from_run),
                carried.len()
            ),
            Self::TaskCarried { task, .. } => write!(f, "task `{task}` carried over"),
            Self::Superseded { step } => write!(f, "superseded before step `{step}`"),
            Self::Uncertain { task, .. } => {
                write!(f, "task `{task}` is uncertain: a person decides")
            }
            Self::UncertainResolved {
                task, decision, by, ..
            } => write!(
                f,
                "task `{task}`: {} by {}",
                decision.as_str(),
                by.as_deref().unwrap_or("a person")
            ),
            Self::PersonAnswered {
                gate, verdict, by, ..
            } => write!(
                f,
                "gate `{gate}`: {} by {}",
                verdict.as_str(),
                by.as_deref().unwrap_or("a person")
            ),
            Self::Verdict {
                step,
                form,
                verdict,
                ..
            } => write!(f, "step `{step}`: {:?} by {form}", verdict.status),
            Self::Filled { name, found_at, .. } => match found_at {
                Some(at) => write!(f, "field `{name}` filled by the model (from {at})"),
                None => write!(f, "field `{name}` filled by the model"),
            },
            Self::Blocked { step, reason, .. } => {
                write!(f, "step `{step}` is blocked: {reason}")
            }
            Self::Unblocked { task, decision, by } => write!(
                f,
                "task `{}`: {} by {}",
                task.as_deref().unwrap_or("-"),
                decision.as_str(),
                by.as_deref().unwrap_or("a person")
            ),
            Self::Paused { step } => write!(f, "paused at step `{step}`"),
            Self::Resumed { step } => write!(f, "resumed at step `{step}`"),
            Self::Unknown => write!(f, "an event of a later release"),
        }
    }
}

#[cfg(test)]
mod person_asked_tests {
    use super::HarnessEvent;
    use serde_json::json;

    #[test]
    fn person_asked_carries_the_role_and_omits_it_when_none_is_named() {
        let old = json!({"event": "person_asked", "step": "s", "gate": "g",
            "instructions": "i", "evidence": []});
        let event: HarnessEvent = serde_json::from_value(old.clone()).unwrap();
        assert!(matches!(
            &event,
            HarnessEvent::PersonAsked { role: None, .. }
        ));
        assert_eq!(serde_json::to_value(&event).unwrap(), old);

        let named = json!({"event": "person_asked", "step": "s", "gate": "g",
            "instructions": "i", "evidence": [], "role": "legal"});
        let event: HarnessEvent = serde_json::from_value(named.clone()).unwrap();
        assert_eq!(serde_json::to_value(&event).unwrap(), named);
    }
}
