// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The structured trace of a run: what the run state carries and a host
//! reads.
//!
//! Swedish Embedded AB implements programmable, data-defined agent harnesses
//! for its clients. If your team needs expertise in declarative agent
//! workflow languages then you can procure our services by sending an email
//! to info@swedishembedded.com.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_hsm::ToolCallId;

/// One structured record of what a run did: the execution trace a
/// checkpoint carries and an inspector reads. Records belong to the run
/// that wrote them — its own run state — and name cross-run operations
/// (child machine ids, tool call ids) explicitly, so nested children stay
/// associated with the parent step that started them, and failures point at
/// the step and operation they came from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum TraceRecord {
    /// A step began executing.
    StepStarted {
        /// The step that began.
        step: String,
        /// The step's primitive, in words (`predict`, `gate`, ...).
        primitive: String,
    },
    /// A step's result was stored; the id of the tool call that produced
    /// it, when the step called a tool.
    StepCompleted {
        /// The step that completed.
        step: String,
        /// The operation's call id, when the step called a tool.
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<ToolCallId>,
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
    /// A `verify` step settled its verdict.
    Verified {
        /// The verifier's kind, in words (`file_exists`, ...).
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
    /// A finished task handed its files to the host.
    Published {
        /// The publish step.
        step: String,
        /// The task whose files these are.
        task: String,
        /// Each file's path and digest.
        files: Vec<sven_vocab::PublishedFile>,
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
    /// An agent asked to set a run variable: whether it was stored, and why
    /// not when it was refused.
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
    /// An item's body failed for good in a loop with `on_item_failure`; it was
    /// rolled back and the loop went on.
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
    /// A model turn was asked again (attempt 1 is the first retry).
    TurnRetried {
        /// The step whose turn it was.
        step: String,
        /// Why: `empty_reply`, `transient`, or what a repair turn answers
        /// (`invalid_answer`, `output_truncated`).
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
        #[serde(skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
    },
    /// A delegate step started a child run.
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
    /// The run failed.
    Failed {
        /// The step that was in flight.
        step: String,
        /// The failure code.
        code: String,
        /// The failure message.
        message: String,
        /// The in-flight operation's id (a tool call's or a child run's),
        /// when the failure belongs to one.
        #[serde(skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
    },
    /// The run reached its terminal outcome.
    Outcome {
        /// The resolved outcome value.
        outcome: Value,
    },
    /// The goal of an agent step changed.
    Goal {
        /// The agent step.
        step: String,
        /// `set`, `turn`, `checked`, `changed`, `cleared`, `met` or
        /// `given_up`.
        change: String,
        /// The goal after the change.
        goal: Box<sven_vocab::goal::Goal>,
        /// The person who decided it, for a person's change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// A person gate asks a person and the run waits.
    PersonAsked {
        /// The gate step.
        step: String,
        /// The gate's name.
        gate: String,
        /// What the person is asked, resolved.
        instructions: String,
        /// What they are pointed at, resolved.
        evidence: Vec<String>,
        /// The role that decides, when the gate names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What is reviewed, resolved, when the gate names it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<sven_vocab::ReviewSubject>,
    },
    /// A person answered a person gate.
    PersonAnswered {
        /// The gate step.
        step: String,
        /// The gate's name.
        gate: String,
        /// Their verdict.
        verdict: sven_vocab::PersonVerdict,
        /// What they found.
        findings: String,
        /// Who answered, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// Their comments on the subject.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        comments: Vec<sven_vocab::ReviewComment>,
    },
    /// The run continues a superseded one: what it carried over.
    Continued {
        /// The run it continues.
        from_run: String,
        /// The tasks carried over, by definition digest.
        carried: Vec<sven_vocab::CarriedTask>,
    },
    /// The walk skipped a task the run carried over.
    TaskCarried {
        /// The task's entry step.
        step: String,
        /// The task.
        task: String,
    },
    /// The run's loop changed and it stopped between tasks: it ended
    /// superseded.
    Superseded {
        /// The step it stopped before.
        step: String,
    },
    /// A task with an effect outside the machine was interrupted; the run
    /// waits for a person to decide what it did.
    Uncertain {
        /// The step the run waits at (the task's entry).
        step: String,
        /// The task.
        task: String,
    },
    /// A message step's verdict was taken (VRD-6): the model's `report` call,
    /// or its answer to the verdict turn.
    Verdict {
        /// The step's task.
        step: String,
        /// The item of a loop the step ran for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        /// Which attempt of the step.
        attempt: u64,
        /// `call` or `turn`.
        form: String,
        /// The verdict.
        verdict: sven_vocab::loop_calls::Verdict,
    },
    /// A field got a value from the model (FLD-13).
    Filled {
        /// The field.
        name: String,
        /// Who gave the value.
        source: sven_vocab::loop_plan::ValueSource,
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
        /// Why.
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
        decision: sven_vocab::Resolution,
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
    /// A person decided what an uncertain task did.
    UncertainResolved {
        /// The step the run waited at.
        step: String,
        /// The task.
        task: String,
        /// `done`, `redo` or `skip`.
        decision: sven_vocab::Resolution,
        /// Who decided, when the host said.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
}
