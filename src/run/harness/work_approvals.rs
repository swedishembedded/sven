// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The approval relay of a served run (work protocol revision 3): a call the
//! descriptor's [`Approvals`] names waits for a decision the server relays.
//!
//! The worker's engine runs under manual approval, so every call that is not
//! read-only reaches [`Relay::gate`]. A call the descriptor names is sent to
//! the server (`POST {run_url}/approvals`) and waits, its reply held here,
//! until a heartbeat answers its decision ([`Relay::decide`]); any other call
//! is approved at once, as a run without approvals would run it. A request
//! the server cannot be told of is refused, never run unasked. A decision
//! only ever narrows: the run's declared capabilities stay the ceiling.
//!
//! Swedish Embedded AB implements solutions for agents that act only once a
//! person has agreed for its clients. If your team needs expertise in
//! human-in-the-loop agent execution then you can procure our services by
//! sending an email to info@swedishembedded.com.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use serde_json::Value;
use sven_control::work::{ApprovalDecision, ApprovalRequest, Approvals};
use sven_sdk::tool::ToolCapability;
use sven_sdk::{CancelToken, HumanGate};
use tokio::sync::oneshot;

use super::work_client::{Client, Superseded};

/// The calls a served run relays, and the replies waiting for decisions.
#[derive(Clone)]
pub(super) struct Relay {
    capabilities: Arc<HashSet<ToolCapability>>,
    tools: Arc<HashSet<String>>,
    waiting: Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>,
}

impl Relay {
    /// The relay for `approvals`; an unknown capability refuses the run.
    pub(super) fn new(approvals: &Approvals) -> Result<Self> {
        let capabilities = approvals
            .capabilities
            .iter()
            .map(|name| {
                ToolCapability::ALL
                    .into_iter()
                    .find(|cap| format!("{cap:?}") == *name)
                    .ok_or_else(|| anyhow!("approvals names an unknown capability `{name}`"))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            capabilities: Arc::new(capabilities),
            tools: Arc::new(approvals.tools.iter().cloned().collect()),
            waiting: Arc::default(),
        })
    }

    fn relays(&self, capability: ToolCapability, tool: Option<&str>) -> bool {
        self.capabilities.contains(&capability) || tool.is_some_and(|t| self.tools.contains(t))
    }

    /// The engine's gate handler. A question is left unanswered (the model
    /// carries on stating its assumption), as in a run without approvals.
    /// When the server answers `409` the run is superseded and stops.
    pub(super) fn gate(
        &self,
        client: Client,
        superseded: Arc<AtomicBool>,
        cancel: CancelToken,
    ) -> impl Fn(HumanGate) + Send + Sync + 'static {
        let relay = self.clone();
        move |gate| {
            let HumanGate::Approval {
                approval_id,
                capability,
                prompt,
                call,
                reply_tx,
                ..
            } = gate
            else {
                return;
            };
            let tool = call.as_ref().map(|c| c.name.clone());
            if !relay.relays(capability, tool.as_deref()) {
                let _ = reply_tx.send(true);
                return;
            }
            let approval_id = approval_id.to_string();
            let request = ApprovalRequest {
                generation: client.login.generation,
                approval_id: approval_id.clone(),
                capability: format!("{capability:?}"),
                tool,
                arguments: call.map(|c| c.args),
                prompt,
            };
            relay
                .waiting
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(approval_id.clone(), reply_tx);
            let (relay, client, superseded, cancel) = (
                relay.clone(),
                client.clone(),
                Arc::clone(&superseded),
                cancel.clone(),
            );
            tokio::spawn(async move {
                let asked: Result<Value> = client.post("approvals", &request).await;
                match asked {
                    Ok(_) => tracing::info!(
                        "call {} waits for a decision ({})",
                        request.tool.as_deref().unwrap_or("-"),
                        request.capability
                    ),
                    Err(e) => {
                        if e.is::<Superseded>() {
                            superseded.store(true, Ordering::SeqCst);
                            cancel.cancel();
                        } else {
                            tracing::warn!("an approval request was not delivered: {e:#}");
                        }
                        relay.answer(&approval_id, false);
                    }
                }
            });
        }
    }

    /// Hands each decision to the call waiting for it; a decision nobody
    /// waits for (repeated, or for a withdrawn request) is ignored.
    pub(super) fn decide(&self, decisions: &[ApprovalDecision]) {
        for decision in decisions {
            if self.answer(&decision.approval_id, decision.approved) {
                tracing::info!(
                    "approval {} {}{}",
                    decision.approval_id,
                    if decision.approved {
                        "approved"
                    } else {
                        "refused"
                    },
                    decision
                        .reason
                        .as_deref()
                        .map(|r| format!(": {r}"))
                        .unwrap_or_default()
                );
            }
        }
        // A request the run stopped waiting for (a pause, a cancel) is
        // withdrawn.
        self.waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|_, reply| !reply.is_closed());
    }

    fn answer(&self, approval_id: &str, approved: bool) -> bool {
        let reply = self
            .waiting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(approval_id);
        reply.is_some_and(|reply| reply.send(approved).is_ok())
    }
}
