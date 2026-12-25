// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The `person` step: a gate whose verdict a person gives.
//!
//! The step records what the person is asked ([`TraceRecord::PersonAsked`],
//! which a host shows) and parks the run in
//! [`HarnessState::WaitingForPerson`] with nothing in flight: no effect is
//! emitted, so nothing is interrupted by a suspension and a checkpoint taken
//! there resumes waiting. The answer is an input event
//! ([`PERSON_ANSWER_SIGNAL`]) naming the gate; one for another gate, or one
//! that arrives while the run is not waiting, settles nothing. The answer is
//! stored as the gate's typed result and the walk continues at `then`,
//! `on_reject` or `on_block`.
//!
//! Swedish Embedded AB implements solutions for putting a person's judgement
//! inside an automated agent workflow for its clients. If your team needs
//! expertise in supervised agent work then you can procure our services by
//! sending an email to info@swedishembedded.com.

use serde_json::{json, Value};
use sven_harness_spec::{PlanPrimitive, PlanStep, SubjectKind};
use sven_hsm::{Context, Event, InternalEvent, Reaction};
use sven_vocab::{PersonAnswer, PersonVerdict, PERSON_ANSWER_SIGNAL};

use super::HarnessMachine;
use crate::run::{HarnessRunState, TraceRecord, Waiting};
use crate::state::HarnessState;

/// Who answered, when the host did not say.
const SOMEONE: &str = "a person";

impl HarnessMachine {
    /// Asks the person: records the question and waits.
    pub(super) fn run_person(
        &mut self,
        run: &mut HarnessRunState,
        step: &PlanStep,
        ctx: &mut Context,
    ) -> Reaction<HarnessState> {
        let PlanPrimitive::Person {
            gate,
            instructions,
            evidence,
            role,
            subject,
            ..
        } = &step.primitive
        else {
            return self.fail_now(run, "internal", "person dispatch reached another step", ctx);
        };
        let text = |value: Value| match value {
            Value::String(text) => text,
            other => other.to_string(),
        };
        run.trace.push(TraceRecord::PersonAsked {
            step: step.id.clone(),
            gate: gate.clone(),
            instructions: text(run.resolve_template(instructions)),
            evidence: evidence
                .iter()
                .map(|e| text(run.resolve_template(e)))
                .collect(),
            role: role.clone(),
            subject: subject.as_ref().map(|s| sven_vocab::ReviewSubject {
                kind: match s.kind {
                    SubjectKind::Changes => sven_vocab::SubjectKind::Changes,
                    SubjectKind::Artifact => sven_vocab::SubjectKind::Artifact,
                    SubjectKind::Item => sven_vocab::SubjectKind::Item,
                },
                of: text(run.resolve_template(&s.of)),
            }),
        });
        self.park(run, step, Waiting::Person);
        run.store(ctx);
        Reaction::Transition {
            target: HarnessState::WaitingForPerson,
            effects: Vec::new(),
            rationale: format!("gate `{gate}` waits for a person"),
        }
    }

    /// The run waits for a person: an answer for the gate it waits at
    /// settles the step; a cancel ends the run; anything else (a tick, an
    /// answer for another gate) changes nothing.
    pub(super) fn on_person(&mut self, event: &Event, ctx: &mut Context) -> Reaction<HarnessState> {
        if matches!(event, Event::UserCancelled) {
            return self.cancel(ctx);
        }
        let Event::Internal(InternalEvent::Custom { name, payload }) = event else {
            return Reaction::Ignored;
        };
        if name != PERSON_ANSWER_SIGNAL {
            return Reaction::Ignored;
        }
        let mut run = self.run_state(ctx);
        let Some(step_id) = run
            .inflight
            .as_ref()
            .filter(|_| run.awaiting == Some(Waiting::Person))
            .map(|inflight| inflight.step.clone())
        else {
            return Reaction::Ignored;
        };
        let Some(PlanPrimitive::Person {
            gate,
            store_as,
            then,
            on_reject,
            on_block,
            ..
        }) = self.plan().step(&step_id).map(|s| s.primitive.clone())
        else {
            return Reaction::Ignored;
        };
        let named = payload.get("gate").and_then(Value::as_str) == Some(gate.as_str());
        let answer = payload
            .get("answer")
            .and_then(|a| serde_json::from_value::<PersonAnswer>(a.clone()).ok());
        let (true, Some(answer)) = (named, answer) else {
            return Reaction::Ignored;
        };
        // An answer for another version of the subject than the one asked
        // changes nothing (ADR 0011): the subject changed after it was given.
        if let (Some(judged), Some(asked)) = (&answer.subject, asked_subject(&run, &step_id)) {
            if judged != &asked {
                return Reaction::Ignored;
            }
        }
        let by = answer.by.clone().unwrap_or_else(|| SOMEONE.to_string());
        run.trace.push(TraceRecord::PersonAnswered {
            step: step_id.clone(),
            gate,
            verdict: answer.verdict,
            findings: answer.findings.clone(),
            by: answer.by.clone(),
            comments: answer.comments.clone(),
        });
        // The repair reads the comments with the findings, each with its
        // place in the subject.
        let findings = std::iter::once(answer.findings.clone())
            .filter(|f| !f.is_empty())
            .chain(answer.comments.iter().map(sven_vocab::ReviewComment::line))
            .collect::<Vec<_>>()
            .join("\n");
        let value = json!({
            "passed": answer.verdict == PersonVerdict::Accept,
            "verdict": answer.verdict.as_str(),
            "kind": answer.verdict.as_str(),
            "findings": findings,
            "detail": findings,
            "comments": answer.comments,
            "by": by,
        });
        run.store_step_value(&step_id, value, store_as.as_deref());
        let next = match answer.verdict {
            PersonVerdict::Accept => then,
            PersonVerdict::Reject => on_reject,
            PersonVerdict::Block => on_block,
        };
        self.settle_step(&mut run, &step_id, &next, ctx)
    }
}

/// The version of the subject the run last asked about at `step`.
fn asked_subject(run: &HarnessRunState, step: &str) -> Option<String> {
    run.trace.iter().rev().find_map(|record| match record {
        TraceRecord::PersonAsked {
            step: s, subject, ..
        } if s == step => Some(subject.as_ref().map(|s| s.of.clone())),
        _ => None,
    })?
}
