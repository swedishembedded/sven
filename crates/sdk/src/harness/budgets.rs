// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The budgets a harness run's model usage is held to: the host's
//! [`RunOptions::max_output_tokens`](crate::RunOptions::max_output_tokens)
//! and the plan's `execution.limits.cost_usd`. Either one, reached, stops the
//! run with a checkpoint ([`RunConclusion::BudgetExhausted`]).
//!
//! A call costs what its provider reported, or else its tokens at the
//! [`TokenPrices`] the host gave. The amount is kept in whole micro-dollars,
//! carried by every checkpoint of the run, so a resumed run goes on from
//! what it had spent instead of starting a fresh budget. Under a ceiling, a
//! call that nobody can price stops the run: spending blind is what the
//! ceiling rules out.
//!
//! Swedish Embedded AB implements solutions for bounding what autonomous
//! agent runs cost for its clients. If your team needs expertise in agent
//! cost control then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sven_bootstrap::UsageGate;

use sven_vocab::{HarnessEvent, SessionEvent};

use crate::run::{RunConclusion, TokenPrices};

/// What the run has used, and the budgets it is held to.
///
/// The model's executor tells it each request's usage before the request
/// completes ([`UsageGate`]), so the verdict on a request is in before the
/// next can be asked for; the run loop only collects it ([`Self::take_stop`]).
pub(super) struct Budgets {
    run_id: String,
    max_output_tokens: Option<u64>,
    limit: Option<u64>,
    spent: Arc<AtomicU64>,
    prices: Option<TokenPrices>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    output_tokens: u64,
    /// The first stop a request's usage called for, until it is collected.
    stop: Option<BudgetStop>,
    /// Set by that first stop and kept: no request is sent after it.
    closed: bool,
}

/// Why the run stops on its usage.
pub(super) struct BudgetStop {
    pub conclusion: RunConclusion,
    /// What the run's observers are told.
    pub event: SessionEvent,
}

impl Budgets {
    /// At most `max_output_tokens` generated tokens and, when the plan sets
    /// one, `limit` micro-dollars, counted into `spent` (what the run had
    /// spent so far).
    pub(super) fn new(
        run_id: &str,
        max_output_tokens: Option<u64>,
        limit: Option<u64>,
        spent: Arc<AtomicU64>,
        prices: Option<TokenPrices>,
    ) -> Self {
        Self {
            run_id: run_id.to_string(),
            max_output_tokens,
            limit,
            spent,
            prices,
            state: Mutex::default(),
        }
    }

    /// The stop of a run that has already spent its ceiling, before it asks
    /// a model again (a resume of an exhausted run).
    pub(super) fn exhausted(&self) -> Option<BudgetStop> {
        let limit = self.limit?;
        let spent = self.spent.load(Ordering::SeqCst);
        (spent >= limit).then(|| exhausted(&self.run_id, COST_BUDGET, spent, limit))
    }

    /// The stop a request's usage has called for, once; the run loop
    /// delivers it.
    pub(super) fn take_stop(&self) -> Option<BudgetStop> {
        self.state().stop.take()
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts the usage `event` reports; the stop it calls for, if any.
    fn count(&self, event: &SessionEvent) -> Option<BudgetStop> {
        let SessionEvent::TokenUsage {
            input,
            output,
            cache_read,
            cache_write,
            cost_usd,
            ..
        } = event
        else {
            return None;
        };
        let output_tokens = {
            let mut state = self.state();
            state.output_tokens += u64::from(*output);
            state.output_tokens
        };
        if let Some(max) = self.max_output_tokens.filter(|max| output_tokens >= *max) {
            return Some(exhausted(&self.run_id, "output_tokens", output_tokens, max));
        }
        // A report of nothing at all is no call to price.
        if [*input, *output, *cache_read, *cache_write] == [0; 4] && cost_usd.is_none() {
            return None;
        }
        let usd = cost_usd.or_else(|| {
            self.prices.as_ref().map(|p| {
                let cached = p.cached_input.unwrap_or(p.input);
                (f64::from(*input) * p.input
                    + f64::from(*cache_write) * p.input
                    + f64::from(*cache_read) * cached
                    + f64::from(*output) * p.output)
                    / 1e6
            })
        });
        let Some(usd) = usd else {
            self.limit?;
            return Some(BudgetStop {
                conclusion: RunConclusion::AgentError,
                event: SessionEvent::Error(
                    "the run's cost cannot be measured: the model reported no price and the \
                     host gave no token prices, so a run bounded by execution.limits.cost_usd \
                     stops"
                        .to_string(),
                ),
            });
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let micro = (usd.max(0.0) * 1e6).round() as u64;
        let spent = self.spent.fetch_add(micro, Ordering::SeqCst) + micro;
        let limit = self.limit?;
        (spent >= limit).then(|| exhausted(&self.run_id, COST_BUDGET, spent, limit))
    }
}

impl UsageGate for Budgets {
    fn record(&self, usage: &SessionEvent) {
        if let Some(stop) = self.count(usage) {
            let mut state = self.state();
            state.closed = true;
            state.stop.get_or_insert(stop);
        }
    }

    fn closed(&self) -> bool {
        self.state().closed
    }
}

/// The budget a cost ceiling is reported as, in micro-dollars.
const COST_BUDGET: &str = "cost_microusd";

fn exhausted(run_id: &str, budget: &str, consumed: u64, limit: u64) -> BudgetStop {
    BudgetStop {
        conclusion: RunConclusion::BudgetExhausted,
        event: SessionEvent::Harness {
            run_id: run_id.to_string(),
            event: HarnessEvent::BudgetExhausted {
                budget: budget.to_string(),
                consumed,
                limit,
            },
        },
    }
}

impl super::HarnessRun {
    /// What the run has spent on model calls so far, in micro-dollars.
    pub(super) fn spent(&self) -> u64 {
        self.spent.load(Ordering::SeqCst)
    }
}
