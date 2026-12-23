// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements agent audit trails that keep every permission
// decision and every memory read reproducible, for its clients. If your team
// needs expertise in auditable agent runtimes you can procure our services by
// sending an email to info@swedishembedded.com.

//! What is known about the calls a step made beyond their arguments and
//! results: the gate's decisions, the memory they read, the skills they
//! loaded, how long they ran and what became of their results.
//!
//! The facts arrive on their own schedule. A decision can be made before the
//! model's call is complete, or after the step that holds the call has closed,
//! so they are kept by call id and written onto whichever step holds the call
//! as `extra.sven.gate`, `extra.sven.memory`, `extra.sven.skill` and
//! `extra.sven.timing`, whenever each appears. What became of a result (what
//! the model was shown, whether it failed, the tool's own output) goes on the
//! call's observation result instead ([`CallResult`]).

use std::collections::BTreeMap;

use atif::{
    CallResult, CallTiming, GateDecision, GateRecord, MemoryRecord, MemoryRetrieval, SkillLoad,
    SkillRecord, TimingRecord, TraceStep,
};

/// Gate decisions, memory retrievals, skill loads and durations, by the id of
/// the call they concern.
#[derive(Debug, Default, Clone)]
pub(crate) struct CallRecords {
    decisions: BTreeMap<String, GateDecision>,
    retrievals: BTreeMap<String, Vec<MemoryRetrieval>>,
    skill_loads: BTreeMap<String, Vec<SkillLoad>>,
    timings: BTreeMap<String, CallTiming>,
    results: BTreeMap<String, CallResult>,
}

impl CallRecords {
    /// Keeps `decision` for its call, replacing an earlier decision about it.
    pub(crate) fn add_decision(&mut self, decision: GateDecision) {
        self.decisions.insert(decision.call_id.clone(), decision);
    }

    /// Keeps `retrieval` for its call, after the call's earlier retrievals.
    pub(crate) fn add_retrieval(&mut self, retrieval: MemoryRetrieval) {
        self.retrievals
            .entry(retrieval.call_id.clone())
            .or_default()
            .push(retrieval);
    }

    /// Keeps `load` for its call, after the call's earlier loads.
    pub(crate) fn add_skill_load(&mut self, load: SkillLoad) {
        self.skill_loads
            .entry(load.call_id.clone())
            .or_default()
            .push(load);
    }

    /// Keeps `timing` for its call, replacing an earlier one: a call runs
    /// once, and a record read back after a resume restates it.
    pub(crate) fn add_timing(&mut self, timing: CallTiming) {
        self.timings.insert(timing.call_id.clone(), timing);
    }

    /// Keeps what became of a call's result, replacing an earlier record of
    /// it.
    pub(crate) fn add_result(&mut self, result: CallResult) {
        self.results.insert(result.call_id.clone(), result);
    }

    /// Writes the records of the calls `step` made into its `extra`, in the
    /// order the step made them, and what became of each result onto the
    /// result. A step that made no call known here is left untouched.
    pub(crate) fn annotate(&self, step: &mut TraceStep) {
        if let Some(observation) = &mut step.observation {
            for entry in &mut observation.results {
                let known = entry
                    .source_call_id
                    .as_ref()
                    .and_then(|id| self.results.get(id));
                if let Some(result) = known {
                    entry.apply_call_result(result);
                }
            }
        }
        let Some(calls) = &step.tool_calls else {
            return;
        };
        let ids: Vec<&str> = calls.iter().map(|c| c.tool_call_id.as_str()).collect();
        let decisions: Vec<GateDecision> = ids
            .iter()
            .filter_map(|id| self.decisions.get(*id).cloned())
            .collect();
        let retrievals: Vec<MemoryRetrieval> = ids
            .iter()
            .filter_map(|id| self.retrievals.get(*id))
            .flatten()
            .cloned()
            .collect();
        let skill_loads: Vec<SkillLoad> = ids
            .iter()
            .filter_map(|id| self.skill_loads.get(*id))
            .flatten()
            .cloned()
            .collect();
        let timings: Vec<CallTiming> = ids
            .iter()
            .filter_map(|id| self.timings.get(*id).cloned())
            .collect();
        if !decisions.is_empty() {
            GateRecord::new(decisions).insert_into_extra(&mut step.extra);
        }
        if !retrievals.is_empty() {
            MemoryRecord::new(retrievals).insert_into_extra(&mut step.extra);
        }
        if !skill_loads.is_empty() {
            SkillRecord::new(skill_loads).insert_into_extra(&mut step.extra);
        }
        if !timings.is_empty() {
            TimingRecord::new(timings).insert_into_extra(&mut step.extra);
        }
    }
}

/// Whether `step` made the call `call_id`.
pub(crate) fn makes_call(step: &TraceStep, call_id: &str) -> bool {
    step.tool_calls
        .iter()
        .flatten()
        .any(|call| call.tool_call_id == call_id)
}
