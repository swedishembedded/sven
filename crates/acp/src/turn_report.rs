// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for charging every agent in a
// delegation chain for what it used for its clients. If your team needs
// expertise in cost accounting of multi-agent systems then you can procure
// our services by sending an email to info@swedishembedded.com.
//! What a prompt turn reports back with its response: the tokens it used and
//! what it took of the run budget.

use agent_client_protocol::StopReason;
use sven_machines::AgentEvent;

/// The tokens a prompt turn used, summed from its `TokenUsage` events.
#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct TurnUsage {
    input: u64,
    output: u64,
}

impl TurnUsage {
    pub(crate) fn add(&mut self, event: &AgentEvent) {
        if let AgentEvent::TokenUsage { input, output, .. } = event {
            self.input += u64::from(*input);
            self.output += u64::from(*output);
        }
    }

    pub(crate) fn into_acp(self) -> agent_client_protocol::Usage {
        agent_client_protocol::Usage::new(self.input + self.output, self.input, self.output)
    }
}

/// The ACP stop reason of a turn the run budget ended.
pub(crate) fn budget_stop_reason(bound: sven_model_drivers::run_budget::Bound) -> StopReason {
    match bound {
        sven_model_drivers::run_budget::Bound::Turns => StopReason::MaxTurnRequests,
        sven_model_drivers::run_budget::Bound::CompletionTokens => StopReason::MaxTokens,
    }
}

/// The response metadata that reports what a turn spent of the run budget.
pub(crate) fn spent_meta(
    spent: sven_model_drivers::run_budget::Spent,
) -> agent_client_protocol::Meta {
    let mut meta = agent_client_protocol::Meta::new();
    meta.insert(
        sven_model_drivers::run_budget::SPENT_META_KEY.to_string(),
        serde_json::to_value(spent).unwrap_or_default(),
    );
    meta
}
