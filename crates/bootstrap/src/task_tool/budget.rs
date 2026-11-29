// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! A sub-agent's share of its parent's run budget: set aside while the child
//! runs, so children running at once never together get more than is left,
//! and settled with what the child reports spending when it ends.

use sven_model_drivers::run_budget::{ChildShare, RunBudgetLimits, Spent};
use tracing::warn;

use super::report::TurnTokens;

/// What a child's turn took of its run budget, from its response metadata.
pub(super) fn budget_spent(meta: Option<&agent_client_protocol::Meta>) -> Option<Spent> {
    let value = meta?.get(sven_model_drivers::run_budget::SPENT_META_KEY)?;
    serde_json::from_value(value.clone())
        .map_err(|e| warn!("task: the child's run-budget report is unreadable: {e}"))
        .ok()
}

/// A child's share of this process's run budget, held while the child runs.
/// Dropping it settles the share: with what the child reported spending, or,
/// when it reported nothing (it failed, was stopped, or never answered), with
/// the whole share, since it may have spent all of it.
pub(super) struct ShareHold {
    share: Option<ChildShare>,
    spent: Option<Spent>,
}

impl ShareHold {
    /// Sets the child's share aside, when a run budget is in force.
    pub(super) fn take() -> Self {
        Self {
            share: sven_model_drivers::run_budget::installed().map(|b| b.reserve_child()),
            spent: None,
        }
    }

    /// What the child may spend: unbounded when no run budget is in force.
    pub(super) fn limits(&self) -> RunBudgetLimits {
        self.share.map(|s| s.limits).unwrap_or_default()
    }

    /// Records what the child's turn took of its budget: what it reported,
    /// or, from a child that reported none, its output tokens.
    pub(super) fn record(&mut self, tokens: &TurnTokens) {
        self.spent = Some(tokens.budget.unwrap_or_else(|| {
            warn!(
                "task: the child reported no run-budget spending; charging its {} output tokens \
                 and no completions",
                tokens.output
            );
            Spent {
                completion_tokens: tokens.output,
                turns: 0,
            }
        }));
    }
}

impl Drop for ShareHold {
    fn drop(&mut self) {
        if let (Some(budget), Some(share)) =
            (sven_model_drivers::run_budget::installed(), self.share)
        {
            budget.settle_child(share, self.spent);
        }
    }
}
