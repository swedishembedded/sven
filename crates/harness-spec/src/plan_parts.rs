// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The parts a compiled plan is made of besides its primitives: a gate's
//! commands, the run's limits and a loop's repetition.
//!
//! Swedish Embedded AB implements programmable, data-defined agent harnesses
//! for its clients. If your team needs expertise in declarative agent
//! workflow languages then you can procure our services by sending an email
//! to info@swedishembedded.com.

use serde::{Deserialize, Serialize};

use crate::expr::Template;

/// One command of a compiled gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanGateStep {
    /// What the gate's result calls the step.
    pub name: String,
    /// The argv, one template per element.
    pub argv: Vec<Template>,
}

/// The plan-level limits, canonicalized (defaults applied).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanLimits {
    /// Most steps per run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u64>,
    /// Most model turns per run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_model_turns: Option<u64>,
    /// Most tool calls per run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_calls: Option<u64>,
    /// The run input that holds the tool-call limit, when it comes from one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tool_calls_input: Option<String>,
    /// Deepest delegation chain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_delegate_depth: Option<u64>,
    /// The most the run may spend on model calls, in millionths of a USD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_microusd: Option<u64>,
}

/// The compiled form of an `iterate` step's repetition, bounds applied.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanIteration {
    /// Once per item of a collection frozen on the first visit.
    ForEach {
        /// Where the collection is read from.
        source: crate::steps::IterateSource,
        /// The item field that names an item, if the items are objects.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        /// The most items taken.
        max_items: u64,
        /// What a resume does with a changed collection.
        #[serde(default, skip_serializing_if = "crate::iterate::Reconcile::is_frozen")]
        reconcile: crate::iterate::Reconcile,
        /// The files an item covers, as templates over the item.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        covers: Vec<Template>,
    },
    /// Until another step ends the loop, at most `max_iterations` times.
    Until {
        /// The most body entries.
        max_iterations: u64,
        /// The run input that lowers the bound for a run.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_iterations_input: Option<String>,
    },
}

/// What a person gate reviews, with the template that names which one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanSubject {
    pub kind: crate::person_gate::SubjectKind,
    pub of: Template,
}
