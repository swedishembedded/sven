//! Extended state.
//!
//! The finite state says *where* the machine is; the [`Context`] says *what is
//! known*. Keeping mutable knowledge out of the state enum is what keeps the
//! number of states finite and the dispatch logic readable (UML "extended state
//! variables"). The kernel treats most of this as opaque key/value data so it
//! stays domain-agnostic; the only fields the kernel itself interprets are the
//! approval/permission fields consulted by the permission gate.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::audit::{AuditRecord, Principal, ToolAuditRecord};
use crate::capability::ToolCapability;
use crate::effect::Effect;
use crate::ids::{ApprovalId, QuestionId, ToolCallId};

/// A pending request for human approval, recorded while the machine waits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingApproval {
    /// The approval being awaited.
    pub approval_id: ApprovalId,
    /// The capability the approved action exercises.
    pub capability: ToolCapability,
    /// Human-readable description.
    pub description: String,
    /// The tool call it gates, when it gates one: approving it lets exactly
    /// that call run. `None` for a decision a machine puts to a person.
    #[serde(default)]
    pub call_id: Option<ToolCallId>,
}

/// A question parked awaiting a human answer, recorded while the machine
/// waits. Unlike [`PendingApproval`], resolving it does not itself grant
/// anything - the caller (an executor, outside the kernel) is responsible for
/// appending the answer as a tool-result message to the thread before posting
/// the matching [`crate::event::Event::HumanAnswered`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PendingQuestion {
    /// The question being awaited.
    pub question_id: QuestionId,
    /// The tool call this question was asked on behalf of.
    pub call_id: ToolCallId,
    /// The id the conversation knows that call by (the model's own id), so
    /// whoever answers appends the answer as that call's result - also after
    /// the session that asked is gone and `call_id` maps to nothing.
    #[serde(default)]
    pub call_ref: String,
    /// The question text shown to the human.
    pub prompt: String,
    /// Offered choices, if any (empty for a free-form question).
    pub options: Vec<String>,
}

/// Safety-related flags.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SafetyState {
    /// Set when the user cancelled; guards can consult this to bail out.
    pub cancelled: bool,
    /// Count of consecutive failures, used to trip recovery/abort guards.
    pub consecutive_failures: u32,
}

/// The tool calls a person has approved.
///
/// An approval is for one call, never for a capability: the next call of the
/// same kind is asked about again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PermissionState {
    /// Calls a person approved in this session.
    #[serde(default)]
    pub approved_calls: HashSet<ToolCallId>,
}

/// The machine's accumulated knowledge.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Context {
    /// The identity that owns this session, if known. `None` for local /
    /// single-user sessions (the historical default). Stamped into every
    /// [`AuditRecord`] appended via [`Context::push_audit`].
    #[serde(default)]
    pub principal: Option<Principal>,
    /// Opaque domain facts (goal, problem statement, constraints, backlog, ...).
    /// Kept generic so the kernel never needs to understand the domain.
    pub facts: serde_json::Map<String, Value>,
    /// Latest opaque tool observations, keyed by an arbitrary domain key.
    pub tool_results: serde_json::Map<String, Value>,
    /// Retry counters keyed by an arbitrary label (e.g. a task id or phase).
    pub retry_counters: HashMap<String, u32>,
    /// Created checkpoint labels, most-recent last.
    pub checkpoints: Vec<String>,
    /// The approval currently being awaited, if any.
    pub pending_approval: Option<PendingApproval>,
    /// The question currently parked awaiting a human answer, if any. A
    /// session with a pending question is not stalled and not failed - see
    /// [`crate::event::Event::QuestionAsked`] for the parking contract.
    #[serde(default)]
    pub pending_question: Option<PendingQuestion>,
    /// Safety flags.
    pub safety: SafetyState,
    /// Approved calls, consulted by the permission gate.
    #[serde(default)]
    pub permissions: PermissionState,
    /// Tools whose full definitions the model asked for, in the order it
    /// asked.
    ///
    /// Session state, so a snapshot restores it and a replay rebuilds it.
    /// The set only grows and never reorders: a provider reuses its cached
    /// prefix only while the tool list it saw is a prefix of the new one.
    /// Grown by [`crate::event::Event::ToolsActivated`]; copied onto every model request a
    /// machine emits (see [`Context::stamp_request`]).
    #[serde(default)]
    pub active_tools: Vec<String>,
    /// For the tools of [`Context::active_tools`] that a numbered call loaded
    /// since the last model request, the number of that call. Lets a call that
    /// finishes late place its tools before those of a later call of the same
    /// reply, never before a tool already offered
    /// ([`Context::activate_tools_of_call`]).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    active_tool_orders: HashMap<String, u64>,
    /// Ids of the skills, subagents and knowledge documents whose activation
    /// condition has held, in the order they were activated.
    ///
    /// Session state like [`Context::active_tools`]: a snapshot restores it, a
    /// replay rebuilds it, and it only grows, so an instruction stays listed
    /// while its condition holds even when the context is rebuilt. Grown by
    /// [`crate::event::Event::InstructionsActivated`]; copied onto every model
    /// request a machine emits (see [`Context::stamp_request`]). The kernel
    /// stores opaque ids and never interprets them.
    #[serde(default)]
    pub active_instructions: Vec<String>,
    /// Append-only audit trail of every dispatch (the event-sourcing spine).
    pub audit: Vec<AuditRecord>,
    /// Per-tool-call audit records (start, denied, approval-required, result).
    ///
    /// Separate from the dispatch audit so tool I/O is auditable independently
    /// of machine transitions.  Does not participate in `replay` (replay only
    /// replays state transitions).
    pub tool_audit: Vec<ToolAuditRecord>,
}

impl Context {
    /// Creates an empty context.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends `record` to the audit trail, stamping the session principal
    /// (tenant + actor) into it first when one is set.
    ///
    /// All kernel code must append dispatch audit records through this method
    /// so attribution is never lost.
    pub fn push_audit(&mut self, mut record: AuditRecord) {
        record.stamp_principal(self.principal.as_ref());
        self.audit.push(record);
    }

    /// Appends `record` to the per-tool-call audit trail, stamping the session
    /// principal (tenant + actor) into it first when one is set.
    ///
    /// All kernel code must append tool audit records through this method so
    /// the durable log attributes tool invocations to a tenant/actor without
    /// needing `call_id` correlation back to a dispatch record.
    pub fn push_tool_audit(&mut self, mut record: ToolAuditRecord) {
        record.stamp_principal(self.principal.as_ref());
        self.tool_audit.push(record);
    }

    /// Records a fact under `key`.
    pub fn set_fact(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.facts.insert(key.into(), value.into());
    }

    /// Reads a fact.
    #[must_use]
    pub fn fact(&self, key: &str) -> Option<&Value> {
        self.facts.get(key)
    }

    /// Records a pending approval.
    pub fn set_pending_approval(&mut self, pending: PendingApproval) {
        self.pending_approval = Some(pending);
    }

    /// Resolves a pending approval by id; when it gates a tool call, that
    /// call may now run. Returns the approved action's capability, or `None`
    /// if the id did not match.
    pub fn approve(&mut self, approval_id: ApprovalId) -> Option<ToolCapability> {
        match self.pending_approval.take() {
            Some(p) if p.approval_id == approval_id => {
                if let Some(call_id) = p.call_id {
                    self.permissions.approved_calls.insert(call_id);
                }
                Some(p.capability)
            }
            other => {
                self.pending_approval = other;
                None
            }
        }
    }

    /// Resolves a pending approval by id as refused: the call it gates does
    /// not run. Returns `false` if the id did not match.
    pub fn refuse(&mut self, approval_id: ApprovalId) -> bool {
        match self.pending_approval.take() {
            Some(p) if p.approval_id == approval_id => true,
            other => {
                self.pending_approval = other;
                false
            }
        }
    }

    /// Records a parked question.
    pub fn set_pending_question(&mut self, pending: PendingQuestion) {
        self.pending_question = Some(pending);
    }

    /// Resolves a parked question by id, clearing it. Returns the
    /// [`ToolCallId`] it was asked on behalf of, or `None` if the id did not
    /// match (a stale/duplicate answer arriving after resolution).
    pub fn resolve_question(&mut self, question_id: QuestionId) -> Option<ToolCallId> {
        match self.pending_question.take() {
            Some(q) if q.question_id == question_id => Some(q.call_id),
            other => {
                self.pending_question = other;
                None
            }
        }
    }

    /// `true` if a person approved the tool call `call_id`.
    #[must_use]
    pub fn is_call_approved(&self, call_id: ToolCallId) -> bool {
        self.permissions.approved_calls.contains(&call_id)
    }

    /// Adds `names` to [`Context::active_tools`], after the tools already
    /// there. A name already present keeps its place. Returns how many were
    /// new.
    pub fn activate_tools(&mut self, names: &[String]) -> usize {
        let before = self.active_tools.len();
        for name in names {
            if !self.active_tools.contains(name) {
                self.active_tools.push(name.clone());
            }
        }
        self.active_tools.len() - before
    }

    /// [`Context::activate_tools`] for the tools call number `order` loaded
    /// (`0`: no call, so after the tools already there).
    ///
    /// Calls of one reply finish in any order, so a numbered call's new tools
    /// go before those that a later-numbered call loaded since the last model
    /// request, which a call that finished first already added. Tools offered
    /// in an earlier request never move: the provider's cached prefix of the
    /// tool list stays valid.
    pub fn activate_tools_of_call(&mut self, names: &[String], order: u64) -> usize {
        if order == 0 {
            return self.activate_tools(names);
        }
        let before = self.active_tools.len();
        let mut at = self
            .active_tools
            .iter()
            .position(|tool| {
                self.active_tool_orders
                    .get(tool)
                    .is_some_and(|o| *o > order)
            })
            .unwrap_or(before);
        for name in names {
            if !self.active_tools.contains(name) {
                self.active_tools.insert(at, name.clone());
                self.active_tool_orders.insert(name.clone(), order);
                at += 1;
            }
        }
        self.active_tools.len() - before
    }

    /// Adds `ids` to [`Context::active_instructions`], after the ones already
    /// there. An id already present keeps its place. Returns how many were
    /// new.
    pub fn activate_instructions(&mut self, ids: &[String]) -> usize {
        let before = self.active_instructions.len();
        for id in ids {
            if !self.active_instructions.contains(id) {
                self.active_instructions.push(id.clone());
            }
        }
        self.active_instructions.len() - before
    }

    /// Copies the session state a model request depends on onto `effect`
    /// when it is a model turn request: the loaded tools
    /// ([`Context::active_tools`]), the active instructions
    /// ([`Context::active_instructions`]) and the label of the `state` the
    /// request was emitted in, so whoever executes the request does not reach
    /// into the context. Any other effect is left as it is. The tools stamped
    /// are now offered, so their order is fixed
    /// ([`Context::activate_tools_of_call`]).
    pub fn stamp_request(&mut self, effect: &mut Effect, state: &str) {
        let Effect::CallLlm { request } = effect else {
            return;
        };
        if !sven_vocab::TurnRequest::is_turn(request) {
            return;
        }
        self.active_tool_orders.clear();
        if let Some(object) = request.as_object_mut() {
            object.insert(
                sven_vocab::turn::ACTIVE_TOOLS_KEY.to_string(),
                Value::from(self.active_tools.clone()),
            );
            object.insert(
                sven_vocab::turn::ACTIVE_INSTRUCTIONS_KEY.to_string(),
                Value::from(self.active_instructions.clone()),
            );
            object.insert(sven_vocab::turn::STATE_KEY.to_string(), Value::from(state));
        }
    }

    /// Increments and returns the retry counter under `key`.
    pub fn bump_retry(&mut self, key: impl Into<String>) -> u32 {
        let entry = self.retry_counters.entry(key.into()).or_insert(0);
        *entry += 1;
        *entry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approve_matching_id_approves_the_call_it_gates() {
        let mut ctx = Context::new();
        let id = ApprovalId::new();
        let call_id = ToolCallId::new();
        ctx.set_pending_approval(PendingApproval {
            approval_id: id,
            capability: ToolCapability::ExecuteShell,
            description: "run build".into(),
            call_id: Some(call_id),
        });
        assert!(!ctx.is_call_approved(call_id));
        assert_eq!(ctx.approve(id), Some(ToolCapability::ExecuteShell));
        assert!(ctx.is_call_approved(call_id));
        assert!(!ctx.is_call_approved(ToolCallId::new()));
        assert!(ctx.pending_approval.is_none());
    }

    #[test]
    fn approve_wrong_id_keeps_pending() {
        let mut ctx = Context::new();
        ctx.set_pending_approval(PendingApproval {
            approval_id: ApprovalId::new(),
            capability: ToolCapability::ExecuteShell,
            description: "x".into(),
            call_id: None,
        });
        assert_eq!(ctx.approve(ApprovalId::new()), None);
        assert!(ctx.pending_approval.is_some());
    }

    #[test]
    fn resolve_question_matching_id_returns_the_call_id_and_clears() {
        let mut ctx = Context::new();
        let question_id = QuestionId::new();
        let call_id = ToolCallId::new();
        ctx.set_pending_question(PendingQuestion {
            question_id,
            call_id,
            call_ref: "q1".into(),
            prompt: "Which framework?".into(),
            options: vec!["Axum".into(), "Actix".into()],
        });
        assert_eq!(ctx.resolve_question(question_id), Some(call_id));
        assert!(ctx.pending_question.is_none());
    }

    #[test]
    fn resolve_question_wrong_id_keeps_pending() {
        let mut ctx = Context::new();
        ctx.set_pending_question(PendingQuestion {
            question_id: QuestionId::new(),
            call_id: ToolCallId::new(),
            call_ref: "q1".into(),
            prompt: "x".into(),
            options: vec![],
        });
        assert_eq!(ctx.resolve_question(QuestionId::new()), None);
        assert!(ctx.pending_question.is_some());
    }

    #[test]
    fn context_without_principal_field_deserializes_to_none() {
        // Contexts serialized before `principal` existed must keep loading.
        let ctx = Context::new();
        let mut json = serde_json::to_value(&ctx).unwrap();
        json.as_object_mut().unwrap().remove("principal");
        let restored: Context = serde_json::from_value(json).unwrap();
        assert_eq!(restored.principal, None);
    }

    #[test]
    fn principal_round_trips_through_serde() {
        let mut ctx = Context::new();
        ctx.principal = Some(Principal::new("acme", "alice").with_role("admin"));
        let json = serde_json::to_string(&ctx).unwrap();
        let restored: Context = serde_json::from_str(&json).unwrap();
        let p = restored.principal.expect("principal survives round-trip");
        assert_eq!(p.tenant_id, "acme");
        assert_eq!(p.actor_id, "alice");
        assert_eq!(p.roles, vec!["admin".to_string()]);
    }

    #[test]
    fn push_audit_stamps_principal_when_set() {
        use crate::event::EventKind;

        let mut ctx = Context::new();
        ctx.push_audit(AuditRecord::ignored("Idle", EventKind::UserMessage));
        assert_eq!(ctx.audit[0].tenant_id, None);
        assert_eq!(ctx.audit[0].actor_id, None);

        ctx.principal = Some(Principal::new("acme", "alice"));
        ctx.push_audit(AuditRecord::ignored("Idle", EventKind::UserMessage));
        assert_eq!(ctx.audit[1].tenant_id.as_deref(), Some("acme"));
        assert_eq!(ctx.audit[1].actor_id.as_deref(), Some("alice"));
    }

    #[test]
    fn retry_counter_increments() {
        let mut ctx = Context::new();
        assert_eq!(ctx.bump_retry("build"), 1);
        assert_eq!(ctx.bump_retry("build"), 2);
        assert_eq!(ctx.bump_retry("test"), 1);
    }
}
