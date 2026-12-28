// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The trace as the unified event stream carries it.
//!
//! A run records its progress once, in its trace; the session-event
//! payloads are that same record in its outward form, so a live view, a
//! replayed trace and a checkpoint describe a run identically rather than
//! through two loosely synchronized representations. Only the step
//! duration is not part of the record: it is a wall-clock measurement the
//! publisher adds when it observes the run, not something a replay
//! reconstructs.
//!
//! Swedish Embedded AB implements embeddable agent runtimes for its
//! clients. If your team needs expertise in building high-throughput
//! services on top of agent state machines then you can procure our
//! services by sending an email to info@swedishembedded.com.

use sven_vocab::HarnessEvent;

use crate::run::TraceRecord;

/// The event one trace record describes. `step_duration_ms` is the
/// publisher's measurement for a [`TraceRecord::StepCompleted`]; zero
/// where no measurement is attached (every other record, and a completed
/// step observed in a burst).
#[must_use]
pub fn harness_event(record: &TraceRecord, step_duration_ms: u64) -> HarnessEvent {
    match record {
        TraceRecord::StepStarted { step, primitive } => HarnessEvent::StepStarted {
            step: step.clone(),
            primitive: primitive.clone(),
        },
        TraceRecord::StepCompleted { step, call_id } => HarnessEvent::StepCompleted {
            step: step.clone(),
            call_id: call_id.as_ref().map(ToString::to_string),
            duration_ms: step_duration_ms,
        },
        TraceRecord::BranchSelected {
            step,
            condition,
            selected,
        } => HarnessEvent::BranchSelected {
            step: step.clone(),
            condition: *condition,
            selected: selected.clone(),
        },
        TraceRecord::IterationStarted { step, total } => HarnessEvent::IterationStarted {
            step: step.clone(),
            total: *total,
        },
        TraceRecord::ItemStarted {
            step,
            item,
            index,
            attempt,
        } => HarnessEvent::ItemStarted {
            step: step.clone(),
            item: item.clone(),
            index: *index,
            attempt: *attempt,
        },
        TraceRecord::TurnRetried {
            step,
            reason,
            attempt,
        } => HarnessEvent::TurnRetried {
            step: step.clone(),
            reason: reason.clone(),
            attempt: *attempt,
        },
        TraceRecord::ItemsInvalidated { step, items } => HarnessEvent::ItemsInvalidated {
            step: step.clone(),
            items: items.clone(),
        },
        TraceRecord::ItemsReconciled {
            step,
            kept,
            invalidated,
            added,
            removed,
        } => HarnessEvent::ItemsReconciled {
            step: step.clone(),
            kept: *kept,
            invalidated: *invalidated,
            added: *added,
            removed: *removed,
        },
        TraceRecord::Published { step, task, files } => HarnessEvent::Published {
            step: step.clone(),
            task: task.clone(),
            files: files.clone(),
        },
        TraceRecord::ItemCompleted { step, item, index } => HarnessEvent::ItemCompleted {
            step: step.clone(),
            item: item.clone(),
            index: *index,
        },
        TraceRecord::VariableSet {
            step,
            name,
            stored,
            answer,
            preview,
        } => HarnessEvent::VariableSet {
            step: step.clone(),
            name: name.clone(),
            stored: *stored,
            answer: answer.clone(),
            preview: preview.clone(),
        },
        TraceRecord::ItemFailed {
            step,
            item,
            index,
            reason,
        } => HarnessEvent::ItemFailed {
            step: step.clone(),
            item: item.clone(),
            index: *index,
            reason: reason.clone(),
        },
        TraceRecord::GateEvaluated {
            step,
            passed,
            kind,
            exit_code,
        } => HarnessEvent::GateEvaluated {
            step: step.clone(),
            passed: *passed,
            kind: kind.clone(),
            exit_code: *exit_code,
        },
        TraceRecord::Verified { verifier, ok } => HarnessEvent::Verified {
            verifier: verifier.clone(),
            ok: *ok,
        },
        TraceRecord::ChildStarted { step, child } => HarnessEvent::ChildStarted {
            step: step.clone(),
            child: child.clone(),
        },
        TraceRecord::ChildCompleted { step, child, ok } => HarnessEvent::ChildCompleted {
            step: step.clone(),
            child: child.clone(),
            ok: *ok,
        },
        TraceRecord::Failed {
            step,
            code,
            message,
            operation,
        } => HarnessEvent::Failed {
            step: step.clone(),
            code: code.clone(),
            message: message.clone(),
            operation: operation.clone(),
        },
        TraceRecord::Outcome { outcome } => HarnessEvent::Completed {
            outcome: outcome.clone(),
        },
        TraceRecord::Goal {
            step,
            change,
            goal,
            by,
        } => HarnessEvent::Goal {
            step: step.clone(),
            change: change.clone(),
            goal: goal.clone(),
            by: by.clone(),
        },
        TraceRecord::PersonAsked {
            step,
            gate,
            instructions,
            evidence,
            role,
            subject,
        } => HarnessEvent::PersonAsked {
            step: step.clone(),
            gate: gate.clone(),
            instructions: instructions.clone(),
            evidence: evidence.clone(),
            role: role.clone(),
            subject: subject.clone(),
        },
        TraceRecord::Continued { from_run, carried } => HarnessEvent::Continued {
            from_run: from_run.clone(),
            carried: carried.clone(),
        },
        TraceRecord::TaskCarried { step, task } => HarnessEvent::TaskCarried {
            step: step.clone(),
            task: task.clone(),
        },
        TraceRecord::Superseded { step } => HarnessEvent::Superseded { step: step.clone() },
        TraceRecord::Uncertain { step, task } => HarnessEvent::Uncertain {
            step: step.clone(),
            task: task.clone(),
        },
        TraceRecord::UncertainResolved {
            step,
            task,
            decision,
            by,
        } => HarnessEvent::UncertainResolved {
            step: step.clone(),
            task: task.clone(),
            decision: *decision,
            by: by.clone(),
        },
        TraceRecord::Verdict {
            step,
            item,
            attempt,
            form,
            verdict,
        } => HarnessEvent::Verdict {
            step: step.clone(),
            item: item.clone(),
            attempt: *attempt,
            form: form.clone(),
            verdict: verdict.clone(),
        },
        TraceRecord::Filled {
            name,
            source,
            found_at,
            step,
            preview,
        } => HarnessEvent::Filled {
            name: name.clone(),
            source: *source,
            found_at: found_at.clone(),
            step: step.clone(),
            preview: preview.clone(),
        },
        TraceRecord::Blocked {
            step,
            task,
            item,
            attempt,
            reason,
            evidence,
            needs,
        } => HarnessEvent::Blocked {
            step: step.clone(),
            task: task.clone(),
            item: item.clone(),
            attempt: *attempt,
            reason: reason.clone(),
            evidence: evidence.clone(),
            needs: needs.clone(),
        },
        TraceRecord::Unblocked { task, decision, by } => HarnessEvent::Unblocked {
            task: task.clone(),
            decision: *decision,
            by: by.clone(),
        },
        TraceRecord::Paused { step } => HarnessEvent::Paused { step: step.clone() },
        TraceRecord::Resumed { step } => HarnessEvent::Resumed { step: step.clone() },
        TraceRecord::PersonAnswered {
            step,
            gate,
            verdict,
            findings,
            by,
            comments,
        } => HarnessEvent::PersonAnswered {
            step: step.clone(),
            gate: gate.clone(),
            verdict: *verdict,
            findings: findings.clone(),
            by: by.clone(),
            comments: comments.clone(),
        },
    }
}
