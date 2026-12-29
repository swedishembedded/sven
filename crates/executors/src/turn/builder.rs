// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How a host configures a [`TurnExecutor`]: the optional collaborators and
//! limits it is built with.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use sven_hsm::ToolCallId;
use sven_tool_registry::ToolRegistry;
use sven_turn::ModelResolver;
use tokio::sync::{oneshot, Mutex as TokioMutex};

use sven_decision::telemetry::DecisionTelemetry;

use super::{
    compaction, cost_gate, segments, CompactionConfig, ContextAssembler, CostPolicy, TurnExecutor,
};
use crate::notices;
use crate::thread_store::ThreadStore;
use crate::usage_gate::UsageGate;

impl TurnExecutor {
    /// Create a new `TurnExecutor`.
    pub fn new(
        default_model: Arc<dyn sven_model::ModelProvider>,
        model_resolver: Option<ModelResolver>,
        tools: Arc<ToolRegistry>,
        store: Arc<Mutex<ThreadStore>>,
        call_id_to_thread: Arc<Mutex<HashMap<ToolCallId, (String, String)>>>,
        cancel_handle: Arc<TokioMutex<Option<oneshot::Sender<()>>>>,
    ) -> Self {
        Self {
            default_model,
            model_resolver,
            tools,
            store,
            call_id_to_thread,
            cancel_handle,
            empty_turns: Arc::new(Mutex::new(HashMap::new())),
            warned: notices::Warned::default(),
            machine_ends_turn: false,
            decisions: None,
            context: None,
            cost: CostPolicy::default(),
            cache_usage: Arc::new(Mutex::new(cost_gate::CacheUsage::default())),
            prompt_counts: Arc::default(),
            recovery: compaction::Recovery::default(),
            cache_ctx: None,
            rebuilds: Vec::new(),
            instructions: None,
            time_budget: None,
            loop_block: None,
            time_notices: std::collections::HashMap::new(),
            late_guidance: None,
            attachment_root: None,
            segments: segments::Segments::default(),
            mentions: None,
            usage_gate: None,
            conversation_turns: None,
            no_tools: false,
            compaction: CompactionConfig::default(),
            cache_totals: Arc::new(Mutex::new(HashMap::new())),
            limits: sven_turn::TurnLimits::default(),
            trace: sven_turn::trace::TurnTrace::default(),
        }
    }

    /// The directory a request's `attachments` are relative to (the
    /// session's project root); a path that leaves it is refused.
    #[must_use]
    pub fn with_attachment_root(mut self, root: Option<std::path::PathBuf>) -> Self {
        self.attachment_root = root;
        self
    }

    /// Send zero tool schemas to the model regardless of what the requesting
    /// machine asks for (`--no-tools`).
    #[must_use]
    pub fn with_no_tools(mut self, no_tools: bool) -> Self {
        self.no_tools = no_tools;
        self
    }

    /// Where the host leaves the tools a person named: the next request
    /// takes them and loads the tools they start, once.
    #[must_use]
    pub fn with_mentions(mut self, mentions: Option<sven_tool_registry::MentionedTools>) -> Self {
        self.mentions = mentions;
        self
    }

    /// Configure proactive compaction (see [`CompactionConfig`]).
    #[must_use]
    pub fn with_compaction_config(mut self, compaction: CompactionConfig) -> Self {
        self.compaction = compaction;
        self
    }

    /// Says, after the notes of every compaction, which tool calls they
    /// replace and how to get their outputs back by id
    /// ([`sven_turn::recall_index`]): for a session whose tools recall from
    /// its journal. Without it the notes are left as the model wrote them.
    #[must_use]
    pub fn with_recall(mut self, recall: bool) -> Self {
        self.recovery.recall = recall;
        self
    }

    /// Configure the limits on each streamed turn (see
    /// [`sven_turn::TurnLimits`]). Defaults to `TurnLimits::default()` (10% of
    /// the model's context window for thinking, 600s thinking stall, 300s
    /// stream idle) when not called.
    #[must_use]
    pub fn with_turn_limits(mut self, limits: sven_turn::TurnLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Records each model request as a stage of `trace`'s turn and sends the
    /// stage's trace context to the model server.
    #[must_use]
    pub fn with_trace(mut self, trace: sven_turn::trace::TurnTrace) -> Self {
        self.trace = trace;
        self
    }

    /// Charges what `telemetry` gathered to the next request's ledger record.
    #[must_use]
    pub fn with_decision_telemetry(mut self, telemetry: Arc<DecisionTelemetry>) -> Self {
        self.decisions = Some(telemetry);
        self
    }

    /// Builds each request's context from the history with `assembler`
    /// instead of sending the history as it is. `None` sends the history.
    #[must_use]
    pub fn with_context_assembler(mut self, assembler: Option<ContextAssembler>) -> Self {
        self.context = assembler;
        self
    }

    /// Announces the instructions whose activation holds with each request and
    /// records newly activated ones in the kernel. `None` announces nothing.
    #[must_use]
    pub fn with_instructions(
        mut self,
        instructions: Option<Arc<sven_turn::instructions::Activator>>,
    ) -> Self {
        self.instructions = instructions;
        self
    }

    /// Tells the model how much of `budget` is left, in a line at the end of
    /// every request (see [`sven_turn::TimeBudget`]). `None`, a run without a
    /// deadline, says nothing.
    #[must_use]
    pub fn with_time_budget(mut self, budget: Option<sven_turn::TimeBudget>) -> Self {
        self.time_budget = budget;
        self
    }

    /// Tells the model the guidance of each server that answered after the
    /// system prompt was built, once, where the prefix stays as it was
    /// ([`sven_turn::LateGuidance`]).
    #[must_use]
    pub fn with_late_guidance(
        mut self,
        servers: Option<sven_turn::server_instructions::SharedServerInstructions>,
    ) -> Self {
        self.late_guidance = servers.map(sven_turn::LateGuidance::new);
        self
    }

    /// Puts the host's loop block on the newest message of every request.
    #[must_use]
    pub fn with_loop_block(mut self, block: Option<sven_turn::SharedLoopBlock>) -> Self {
        self.loop_block = block;
        self
    }

    /// Hands the turns of `conversation` steps to `turns` (SL-SPEC-014 SCX-7).
    #[must_use]
    pub fn with_conversation_turns(
        mut self,
        turns: Option<Arc<dyn crate::ConversationTurns>>,
    ) -> Self {
        self.conversation_turns = turns;
        self
    }

    /// Holds every request to `gate`: its usage is counted before the request
    /// completes, and no request is sent once the gate is closed.
    #[must_use]
    pub fn with_usage_gate(mut self, gate: Option<Arc<dyn UsageGate>>) -> Self {
        self.usage_gate = gate;
        self
    }
}
