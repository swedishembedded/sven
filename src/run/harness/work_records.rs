// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The records and summary a served run reports (work protocol revision 2):
//! its structured trace, its ATIF trajectory and the audit log of the
//! worker's episode, and the plan and bundle digests with the last verdict of
//! every gate, so the server can keep an execution record and a verification
//! record apart from the run's deliverables.
//!
//! Swedish Embedded AB implements solutions for auditable records of what
//! automated agents did for its clients. If your team needs expertise in
//! verifiable agent execution then you can procure our services by sending
//! an email to info@swedishembedded.com.

use std::path::Path;

use anyhow::{Context, Result};
use sven_control::work::{CommittedFile, GateResult, RunSummary, RECORD_NAMES};
use sven_sdk::harness_plan::HarnessPlan;
use sven_sdk::{HarnessOutcome, TraceRecord};

use super::work_client::Record;

/// The name of the run's audit log in its scratchpad.
const AUDIT_FILE: &str = "audit.jsonl";

/// The run's records, in [`RECORD_NAMES`] order: the trace as JSON lines,
/// the trajectory when the run built one, and the audit log in `scratchpad`
/// when it holds one.
pub(super) fn records(
    outcome: &HarnessOutcome,
    trajectory: Option<serde_json::Value>,
    scratchpad: Option<&Path>,
) -> Result<Vec<Record>> {
    let [trace_name, trajectory_name, audit_name] = RECORD_NAMES;
    let mut trace = Vec::new();
    for record in &outcome.trace {
        serde_json::to_writer(&mut trace, record)?;
        trace.push(b'\n');
    }
    let mut records = vec![Record {
        name: trace_name,
        bytes: trace,
    }];
    if let Some(trajectory) = trajectory {
        records.push(Record {
            name: trajectory_name,
            bytes: serde_json::to_vec(&trajectory)?,
        });
    }
    if let Some(file) = scratchpad.map(|dir| dir.join(AUDIT_FILE)) {
        if file.is_file() {
            records.push(Record {
                name: audit_name,
                bytes: std::fs::read(&file).with_context(|| file.display().to_string())?,
            });
        }
    }
    Ok(records)
}

/// What the run ran and how its gates judged it, naming `records`.
pub(super) fn summary(
    plan: &HarnessPlan,
    bundle_digest: Option<String>,
    outcome: &HarnessOutcome,
    records: Vec<CommittedFile>,
) -> RunSummary {
    RunSummary {
        plan_digest: plan.digest.clone(),
        bundle_digest,
        steps: outcome.steps,
        gates: gates(plan, &outcome.trace),
        records,
    }
}

/// Every gate the trace evaluated, by its task and name in the document, as
/// its last evaluation judged it, in the order each was first evaluated.
fn gates(plan: &HarnessPlan, trace: &[TraceRecord]) -> Vec<GateResult> {
    let mut gates: Vec<GateResult> = Vec::new();
    for record in trace {
        let TraceRecord::GateEvaluated {
            step,
            passed,
            kind,
            exit_code,
        } = record
        else {
            continue;
        };
        let origin = plan.source_map.get(step);
        let gate = origin
            .and_then(|o| o.check.clone())
            .unwrap_or_else(|| step.clone());
        let task = origin.and_then(|o| o.task.clone());
        let index = match gates.iter().position(|g| g.gate == gate && g.task == task) {
            Some(i) => i,
            None => {
                gates.push(GateResult {
                    gate,
                    task,
                    passed: false,
                    kind: String::new(),
                    exit_code: None,
                    evaluations: 0,
                });
                gates.len() - 1
            }
        };
        let entry = &mut gates[index];
        entry.passed = *passed;
        entry.kind.clone_from(kind);
        entry.exit_code = *exit_code;
        entry.evaluations += 1;
    }
    gates
}

/// The most trace records a worker holds for the stream while heartbeats
/// fail; older ones are dropped (the server sees the gap, `trace.jsonl` keeps
/// them).
const STREAM_HELD: usize = 4096;

/// The run's trace as a heartbeat streams it (revision 3): the records since
/// the last answered heartbeat, numbered from the first this worker saw.
pub(super) struct TraceStream {
    feed: tokio::sync::broadcast::Receiver<TraceRecord>,
    held: std::collections::VecDeque<serde_json::Value>,
    /// The number of the first held record.
    from: u64,
}

impl TraceStream {
    pub(super) fn new(feed: tokio::sync::broadcast::Receiver<TraceRecord>) -> Self {
        Self {
            feed,
            held: std::collections::VecDeque::new(),
            from: 0,
        }
    }

    /// The records to send with the next heartbeat, none when nothing new.
    pub(super) fn batch(&mut self) -> Option<sven_control::work::TraceBatch> {
        use tokio::sync::broadcast::error::TryRecvError;
        loop {
            match self.feed.try_recv() {
                Ok(record) => {
                    if let Ok(value) = serde_json::to_value(&record) {
                        self.held.push_back(value);
                    }
                }
                // Records the feed could not keep: a gap the numbering shows.
                Err(TryRecvError::Lagged(lost)) => {
                    self.from += self.held.len() as u64 + lost;
                    self.held.clear();
                }
                Err(TryRecvError::Empty | TryRecvError::Closed) => break,
            }
        }
        while self.held.len() > STREAM_HELD {
            self.held.pop_front();
            self.from += 1;
        }
        (!self.held.is_empty()).then(|| sven_control::work::TraceBatch {
            from: self.from,
            records: self.held.iter().cloned().collect(),
        })
    }

    /// The server has the records `sent` named.
    pub(super) fn delivered(&mut self, sent: &sven_control::work::TraceBatch) {
        let count = sent.records.len().min(self.held.len());
        self.held.drain(..count);
        self.from += count as u64;
    }
}
