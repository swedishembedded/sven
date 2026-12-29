// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! [`RuntimeBuilder`] - constructs a kernel-based runtime from config.
//!
//! This is the single entry point for constructing a runtime: it produces an
//! [`ErasedRuntime`] driven by a machine fetched from
//! [`sven_machines::ModeRegistry`].
//!
//! # Usage
//!
//! ```rust,ignore
//! let (runtime, channels) = RuntimeBuilder::new(config)
//!     .with_mode("agent")
//!     .build()
//!     .await?;
//!
//! // Seed the machine with the first user message.
//! runtime.post(Event::UserMessage { text: "Hello".into() }).await;
//!
//! // Frontend holds the other end of the channels.
//! let question = channels.question_rx.recv().await;
//! ```

use std::sync::Arc;

use crate::Config;
use sven_executors::{user::ApprovalRequest, user::UserQuestion};
use sven_hsm::Principal;
use sven_kernel::{DispatchBarrier, EffectExecutor, ErasedRuntime, RuntimeHooks};
use sven_mcp_client::{McpEvent, McpManager};
use sven_model::Message;
use sven_model_drivers::ModelConfig;
use sven_tool_api::PermissionRequester;
use sven_tools_agent::QuestionRequest;
use sven_turn::trace::{Outcome, Stage};
use sven_vocab::{AgentMode, ApprovalMode};
use tokio::sync::mpsc;

use crate::context::{BuiltinTools, RuntimeContext, ToolSetProfile};
use crate::registry::{build_tool_registry_with_integrations, IntegrationProviders};
use crate::session_executor::{self, ExecutorParts, ToolExecutorFactory, UserGates};
use crate::{context_wiring::ContextWiring, instruction_wiring::InstructionWiring};

pub use crate::session_handles::{KernelChannels, RuntimeHandle, SessionBundle};

// ── RuntimeBuilder ────────────────────────────────────────────────────────────

/// Constructs a kernel-based [`ErasedRuntime`] from a [`Config`].
///
/// This is the sole builder for a wired runtime: it assembles the tool
/// registry, MCP manager, executors, and HSM machine into a running kernel.
pub struct RuntimeBuilder {
    config: Arc<Config>,
    mode: String,
    runtime_ctx: RuntimeContext,
    allow_interactive_oauth: bool,
    wait_for_mcp_tools_ms: Option<u64>,
    /// Per-session model config override (overrides `config.model`).
    model_cfg_override: Option<ModelConfig>,
    /// Tool-level question channel: forwarded into the tool registry so
    /// tools that call `ask_user` can route questions to the TUI modal.
    tool_question_tx: Option<mpsc::Sender<QuestionRequest>>,
    /// See [`RuntimeBuilder::with_parked_questions`].
    park_questions: bool,
    /// See [`RuntimeBuilder::with_approval_mode`].
    approval_mode: ApprovalMode,
    /// See [`RuntimeBuilder::with_parked_approvals`].
    park_approvals: bool,
    /// Conversation history to seed into the machine's thread before the
    /// first turn (used when resuming or switching sessions).
    initial_history: Vec<Message>,
    /// Optional permission requester for tool-call approval gating
    /// (e.g., ACP sends `session/request_permission` to the IDE).
    permission_requester: Option<Arc<dyn PermissionRequester>>,
    /// Shared abort slot wired into the `TurnExecutor`. The TUI drops
    /// the sender (via `send_abort_signal`) to cancel an in-flight LLM turn.
    cancel_handle: Option<Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>>,
    decoding: sven_turn::Decoding,
    child_records: Option<crate::child_records::ChildRecords>,
    /// See [`RuntimeBuilder::with_audit_log_path`].
    audit_log_path: Option<std::path::PathBuf>,
    /// When set, this executor replaces the default [`CompositeExecutor`]
    /// entirely (see [`Self::with_effect_executor`]).
    effect_executor: Option<Box<dyn EffectExecutor>>,
    /// When set, this factory builds the executor for the composite's tool
    /// slot only (see [`Self::with_tool_executor_override`]); all other default
    /// executors stay wired.
    tool_executor_override: Option<ToolExecutorFactory>,
    /// Identity the session runs on behalf of (see [`Self::with_principal`]).
    /// `None` (the default) preserves the historical single-user behaviour.
    principal: Option<Principal>,
    /// When set, this provider is used instead of the one
    /// `sven_model_drivers::from_config` would construct (see
    /// [`Self::with_model_provider`]).
    model_provider_override: Option<Arc<dyn sven_model::ModelProvider>>,
    model_roles: Option<sven_turn::ModelResolver>,
    /// Kernel state to resume into instead of starting from the machine's
    /// initial state. See [`RuntimeBuilder::with_kernel_snapshot`].
    kernel_snapshot: Option<sven_hsm::Snapshot>,
    dispatch_barrier: Option<DispatchBarrier>,
    /// Domain facts seeded into the session's context before it starts.
    /// See [`RuntimeBuilder::with_context_facts`].
    context_facts: serde_json::Map<String, serde_json::Value>,
    /// See [`RuntimeBuilder::with_builtin_tools`].
    builtin_tools: BuiltinTools,
    /// Tools registered on top of the built-in set. See
    /// [`RuntimeBuilder::with_extra_tools`].
    extra_tools: Vec<Arc<dyn sven_tool_api::Tool>>,
    /// Mode registry to look the machine up in, when not the default one.
    /// See [`RuntimeBuilder::with_mode_registry`].
    mode_registry: Option<Arc<sven_machines::ModeRegistry>>,
    /// The interactive [`AgentMode`] this session runs as (see
    /// [`Self::with_agent_mode`]). Narrows the mode's registered permission
    /// policy - a `Plan`/`Research` session never writes files, whatever
    /// machine runs - and seeds the tool registry's mode lock. `None`
    /// preserves the historical full-agent behaviour.
    agent_mode: Option<AgentMode>,
    /// The conversation's loop, which the session's `loop` tool reaches
    /// ([`Self::with_conversation_loop`]).
    conversation_loop: Option<Arc<dyn crate::loop_tool::ConversationLoop>>,
    /// A pre-built, already-connected [`McpManager`] to reuse instead of
    /// creating a fresh one (see [`Self::with_mcp_manager`]). Interactive
    /// frontends share one manager across session rebuilds so the TUI's manager
    /// handle and MCP connections stay valid when mode/model changes.
    shared_mcp_manager: Option<Arc<McpManager>>,
    /// The named harness documents this session's `delegate` and `parallel`
    /// steps may resolve their children against. See
    /// [`Self::with_harnesses`].
    harnesses: Arc<sven_harness_runtime::HarnessRegistry>,
    /// An explicit machine and its permission policy, replacing the mode
    /// registry's lookup. See [`Self::with_machine`].
    machine_override: Option<(
        Box<dyn sven_hsm::submachine::ErasedMachine>,
        sven_hsm::PermissionPolicy,
    )>,
}

mod options;
mod servers;

impl RuntimeBuilder {
    /// Create a builder with the given configuration.
    ///
    /// `mode` selects the machine from [`crate::mode_registry`] (e.g.
    /// `"agent"` or `"verified-task"`). Defaults to `"agent"` if empty.
    pub fn new(config: Arc<Config>, mode: impl Into<String>) -> Self {
        let mode = Some(mode.into())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "agent".to_string());
        Self {
            config,
            mode,
            runtime_ctx: RuntimeContext::empty(),
            allow_interactive_oauth: true,
            wait_for_mcp_tools_ms: None,
            model_cfg_override: None,
            tool_question_tx: None,
            park_questions: false,
            park_approvals: false,
            approval_mode: ApprovalMode::Auto,
            initial_history: Vec::new(),
            permission_requester: None,
            cancel_handle: None,
            decoding: sven_turn::Decoding::default(),
            child_records: None,
            audit_log_path: None,
            effect_executor: None,
            tool_executor_override: None,
            principal: None,
            model_provider_override: None,
            model_roles: None,
            kernel_snapshot: None,
            dispatch_barrier: None,
            context_facts: serde_json::Map::new(),
            builtin_tools: BuiltinTools::default(),
            extra_tools: Vec::new(),
            mode_registry: None,
            agent_mode: None,
            conversation_loop: None,
            shared_mcp_manager: None,
            harnesses: Arc::new(sven_harness_runtime::HarnessRegistry::new()),
            machine_override: None,
        }
    }

    /// Build the runtime. Returns the [`ErasedRuntime`], a cheap
    /// [`RuntimeHandle`] for posting events, the [`KernelChannels`] for
    /// the frontend, the [`McpManager`], and the MCP event receiver.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The mode is not registered in the mode registry.
    /// - The model provider cannot be initialised from config.
    pub async fn build(
        mut self,
    ) -> anyhow::Result<(
        ErasedRuntime,
        RuntimeHandle,
        KernelChannels,
        Arc<McpManager>,
        mpsc::Receiver<McpEvent>,
    )> {
        let trace = self.runtime_ctx.trace.clone();
        let profile = self.config.agent.profile;
        self.builtin_tools = profile.builtin_tools(self.builtin_tools);
        // ── Look up machine ───────────────────────────────────────────────────
        // Before anything starts: a session that cannot run as asked fails
        // here. The mode's policy comes from its registration, never guessed
        // from its name, so an unregistered mode is refused outright -
        // unless the caller supplied its own machine, which carries its own
        // policy and answers for what it may do.
        let harness_session = self.machine_override.is_some();
        let (machine, policy) = crate::mode_policy::session_machine(
            self.machine_override.take(),
            self.mode_registry.take(),
            &self.mode,
            self.agent_mode,
            self.approval_mode,
        )?;

        // ── Decisions ─────────────────────────────────────────────────────────
        let decision = crate::decision_ranker::runtime_for(&self.config).await?;

        // ── Model provider and MCP servers ───────────────────────────────────
        // Resolved together: the servers connect while the model is probed, so
        // a session that waits for them (tools listed in full) waits only for
        // the longer of the two.
        let model_cfg = self
            .model_cfg_override
            .clone()
            .unwrap_or(self.config.model.clone());
        let resolving = Self::resolve_model(
            self.model_provider_override.take(),
            self.runtime_ctx.trace.clone(),
            model_cfg.clone(),
        );
        let (model, (mcp_manager, mcp_event_rx, servers_settled)) =
            tokio::try_join!(resolving, self.connect_servers())?;

        // ── Build tool registry ───────────────────────────────────────────────
        // Seed the mode lock from the interactive mode so in-session `/mode`
        // reads and mode-scoped tool views reflect the active mode.
        let mode_lock = Arc::new(tokio::sync::Mutex::new(
            self.agent_mode.unwrap_or(AgentMode::Agent),
        ));
        let (tool_event_tx, tool_event_rx) =
            tokio::sync::mpsc::channel::<sven_tool_api::events::ToolEvent>(64);
        let mut runtime = self.runtime_ctx.to_agent_runtime();
        runtime.append_system_prompt = self.runtime_ctx.append_system_prompt.take();
        runtime.system_prompt_override = self
            .runtime_ctx
            .system_prompt(self.config.agent.system_prompt.as_ref());
        runtime.disclosure = self.config.instruction_disclosure();
        // Without the discovery tool there is nowhere to read the rest of a
        // server's guidance: the prompt carries it whole.
        if self.config.tools.disclosure.mode != sven_tool_registry::Disclosure::Deferred
            || runtime.no_tools
        {
            runtime.disclosure.servers = sven_turn::instructions::ListingDisclosure::Full;
        }
        crate::mcp_setup::follow_instructions(&mcp_manager, &runtime.server_instructions).await;
        runtime.dropped_sections = self.config.agent.dropped_sections()?;
        if profile == crate::RunProfile::Compact {
            crate::compact_profile::fix_prompt(&mut runtime);
        }

        let todos = Arc::new(tokio::sync::Mutex::new(Vec::<
            sven_tool_api::events::TodoItem,
        >::new()));
        let buffer_store = Arc::new(tokio::sync::Mutex::new(
            sven_tools_fs::OutputBufferStore::new(),
        ));

        // Channels exist before the tools: a `task` sub-agent asks this session's gate.
        let (question_tx, question_rx) = mpsc::channel::<UserQuestion>(16);
        let (approval_tx, approval_rx) = mpsc::channel::<ApprovalRequest>(16);
        let root = self.runtime_ctx.project_root.as_deref();
        let span = trace.open(Stage::ContextBuild);
        let context = ContextWiring::for_session(
            &self.config,
            root,
            self.kernel_snapshot.as_ref(),
            &mut self.context_facts,
        );
        span.finish(Outcome::Ok);
        #[cfg(feature = "memory")]
        let memory_store = {
            let span = trace.open(Stage::MemoryOpen);
            let store = self.runtime_ctx.memory_store().await;
            span.finish(Outcome::Ok);
            store
        };
        let registry_span = trace.open(Stage::ToolRegistry);
        let decision_notices = tool_event_tx.clone();
        let integration_providers =
            IntegrationProviders::for_session(crate::registry::SessionIntegrations {
                permission_requester: self.permission_requester.clone(),
                approval_mode: self.approval_mode,
                approval_tx: &approval_tx,
                config: &self.config,
                #[cfg(feature = "memory")]
                memory_store,
                near_match: crate::delegation_decision::for_session(&decision, &decision_notices),
                chunks: context.as_ref().map(ContextWiring::session),
                connectors: crate::connectors::provider_for(&self.config, &mcp_manager),
                journal: self.runtime_ctx.journal.clone(),
            })
            .await;

        let mode = self.agent_mode.unwrap_or(AgentMode::Agent);
        let q = self.tool_question_tx.clone();
        let tool_profile = ToolSetProfile::for_selection(
            self.builtin_tools,
            mode,
            root,
            q,
            self.park_questions,
            todos,
            buffer_store,
        );
        // The registry describes the model this session actually runs on, which
        // an override may have replaced (sub-agents are told to use it).
        let mut registry_config = Config {
            model: model_cfg.clone(),
            ..(*self.config).clone()
        };
        // sven's own sessions (their tool set detected) run other models with
        // this machine's sign-in; an embedding host's preset registers its own.
        registry_config.tools.media.offered = matches!(self.builtin_tools, BuiltinTools::Detect);
        let mut tool_registry = match tool_profile {
            Some(profile) => build_tool_registry_with_integrations(
                &registry_config,
                model.clone(),
                profile,
                mode_lock.clone(),
                tool_event_tx,
                runtime.clone(),
                integration_providers,
            ),
            // No built-in tools, yet a journaled session's earlier outputs
            // stay recallable by id (D-11, CTX-3).
            None => crate::registry::evidence_only(&integration_providers, &runtime.path_scope),
        };

        #[cfg(feature = "android")]
        crate::modes::register_mode_tools(
            &self.mode,
            &mut tool_registry,
            self.tool_question_tx.clone(),
            self.park_questions,
        );

        let (mut deferred, skill_ranker) = crate::decision_ranker::session_rankers(
            &self.config,
            &runtime,
            &mode_lock,
            &decision,
            decision_notices,
        );
        if let Some(deferred) = &mut deferred {
            deferred.settled.clone_from(&servers_settled);
        }
        let discovery_index = deferred.as_ref().map(|d| d.index.clone());
        crate::registry::complete(
            &mut tool_registry,
            crate::registry::Completion {
                mcp_tools: mcp_manager.tools().await,
                extra_tools: std::mem::take(&mut self.extra_tools),
                deferred,
                profile,
                skill_ranker,
                skills: runtime.skills.clone(),
                hide_skill_locations: self.config.tools.hide_locations,
                disabled: &self.config.tools.disabled,
                only: self.config.tools.only.as_deref(),
            },
        );

        crate::tool_discovery::preload(
            &tool_registry,
            &self.config.tools.preload,
            self.config.agent.orchestration == crate::config::Orchestration::Plan,
            AgentMode::from_name(&self.mode).unwrap_or(AgentMode::Agent),
            servers_settled.is_some(),
        );

        if let Some(requester) = self.permission_requester {
            tool_registry.set_permission_requester(requester);
        }
        registry_span.finish(Outcome::Ok);
        crate::loop_tool::finish_session(
            &mut tool_registry,
            &runtime.skills,
            self.conversation_loop.as_ref(),
            (&self.config, self.runtime_ctx.project_root.as_deref()),
            // A session a loop drives always has the tool: its prompts are
            // answered with `report` and `fill` (SL-SPEC-014 VRD-1).
            self.conversation_loop.is_some()
                || (profile != crate::RunProfile::Compact
                    && !runtime.no_tools
                    && self.builtin_tools != BuiltinTools::None),
        );

        let ask_question_available = tool_registry.get("ask_question").is_some();
        let tool_registry = Arc::new(tool_registry);
        // Clone for the RuntimeHandle before the registry is moved into the
        // ToolExecutor below (frontends reach it for MCP tool hot-swap).
        let tool_registry_for_handle = Arc::clone(&tool_registry);
        if let Some(settled) = &servers_settled {
            settled.bind(&tool_registry, &self.config.tools.preload);
            tool_registry
                .set_pending(Arc::clone(settled) as Arc<dyn sven_tool_registry::PendingTools>);
        }

        // `tool_event_rx` is forwarded onto the kernel's `ObservationSink` once
        // one exists - see the `spawn_tool_event_forwarder` call below, after
        // `erased_runtime` is spawned. It is *not* dropped here; TurnExecutor
        // does not read `ToolEvent`s itself (only the kernel's own `UiEvent`
        // plane), but several tools (`task`, `todo`, `system`) still report
        // through this side channel - see that function's doc comment for the
        // full history.

        // ── Conversation ──────────────────────────────────────────────────────
        // Shared by the TurnExecutor and the ToolExecutor so appended tool
        // results can be retrieved per thread; seeded before any dispatch.
        if let Some(index) = &discovery_index {
            crate::tool_discovery::fix_index(
                index,
                &tool_registry,
                self.agent_mode.unwrap_or(AgentMode::Agent),
            );
        }
        let span = trace.open(Stage::SystemPrompt);
        let (conv_store, call_id_to_thread) = crate::session_start::seed_conversation(
            crate::session_start::ConversationSeed {
                mode: &self.mode,
                agent_mode: self.agent_mode.unwrap_or(AgentMode::Agent),
                runtime_ctx: &self.runtime_ctx,
                context: &context,
                config: &self.config,
                initial_history: &self.initial_history,
                snapshot: self.kernel_snapshot.as_ref(),
            },
            &mut runtime,
            &tool_registry,
        );
        span.finish(Outcome::Ok);
        // Clone for the RuntimeHandle before the store is moved into the
        // ToolExecutor below (frontends reach it for history seeding / resume).
        let conv_store_for_handle = Arc::clone(&conv_store);

        // A parked question's durable record is the same whichever surface
        // drives this session, so the drain is wired here, once.
        let parked_tx = crate::session_handles::spawn_parked_question_ledger();

        // Shared mirror of the kernel's audit trail: the runtime syncs it
        // around every dispatch and then executes `PersistAudit` itself, so
        // the AuditExecutor flushes the full hash-chained records after each
        // dispatch (machines never emit `PersistAudit`).
        //
        // Concurrent sessions on the same project root share this log file;
        // the AuditExecutor serializes appends via an advisory lock on a
        // `<log>.lock` sidecar and re-reads the chain tip under it, so
        // interleaved sessions extend one linear, verifiable chain. Records
        // of different tenants are intermingled in the shared file but every
        // dispatch and tool record carries tenant/actor attribution, so
        // per-tenant views can be filtered out of the log.
        let audit_trail = sven_hsm::AuditTrailHandle::new();

        // ── Assemble executor ─────────────────────────────────────────────────
        let kernel_span = trace.open(Stage::KernelStart);
        let cancel_handle = self
            .cancel_handle
            .clone()
            .unwrap_or_else(|| Arc::new(tokio::sync::Mutex::new(None)));

        let gates = UserGates {
            questions: question_tx,
            approvals: approval_tx,
            approval_mode: self.approval_mode,
            park_approvals: self.park_approvals,
        };
        let child_spawner = session_executor::child_spawner(
            &self.harnesses,
            &model,
            &self.config,
            &tool_registry,
            &gates,
            session_executor::ChildSetup {
                project_root: self.runtime_ctx.project_root.as_deref(),
                decoding: self.decoding,
                records: self.child_records.clone(),
            },
        );

        // The default composite wires every effect kind; a caller-supplied
        // executor (see `with_effect_executor`) replaces it wholesale.
        let executor = session_executor::compose(
            self.effect_executor,
            ExecutorParts {
                gates,
                model_roles: self.model_roles.clone(),
                model: model.clone(),
                config: Arc::clone(&self.config),
                tool_registry,
                conv_store: Arc::clone(&conv_store),
                call_id_to_thread: Arc::clone(&call_id_to_thread),
                cancel_handle,
                no_tools: runtime.no_tools,
                decoding: self.decoding,
                decision_telemetry: Arc::clone(decision.telemetry()),
                context,
                instructions: InstructionWiring::new(&runtime, &self.mode),
                audit_trail: audit_trail.clone(),
                audit_log_path: self.audit_log_path.take(),
                parked_tx,
                tool_executor_override: self.tool_executor_override.take(),
                reconcile_capabilities: harness_session,
                time_budget: self.runtime_ctx.time_budget,
                loop_block: self.runtime_ctx.loop_block.clone(),
                server_guidance: Some(runtime.server_instructions.clone()),
                usage_gate: self.runtime_ctx.usage_gate.clone(),
                conversation_turns: self.runtime_ctx.conversation_turns.clone(),
                mentioned_tools: runtime.mentioned_tools.clone(),
                trace: self.runtime_ctx.trace.clone(),
                recall: self.runtime_ctx.journal.is_some(),
            },
        );

        // ── Spawn runtime ─────────────────────────────────────────────────────
        // A harness fans out only when a child spawner is installed
        // (`parallel_execution`), never emitting orphaned submachine effects.
        let mut machine = machine;
        let init_ctx = crate::session_start::initial_context(
            machine.as_mut(),
            self.kernel_snapshot.take(),
            crate::session_start::ContextSeed {
                config: &self.config,
                caller_facts: std::mem::take(&mut self.context_facts),
                ask_question_available,
                principal: self.principal.clone(),
                parallel_execution: child_spawner.is_some(),
            },
        )?;
        let erased_runtime = ErasedRuntime::spawn_with_hooks(
            machine,
            init_ctx,
            policy,
            executor,
            64,
            child_spawner,
            RuntimeHooks {
                audit_trail,
                barrier: self.dispatch_barrier.take(),
            },
        );

        // Forward the legacy `ToolEvent` side channel onto the kernel's own
        // `ObservationSink` now that one exists (`erased_runtime.observations()`
        // is only available after the runtime is spawned, which is why this
        // isn't done up where `tool_event_rx` was created). See
        // `spawn_tool_event_forwarder`'s doc comment.
        crate::tool_events::spawn_tool_event_forwarder(
            tool_event_rx,
            erased_runtime.observations(),
            Arc::clone(&conv_store_for_handle),
        );

        let handle = RuntimeHandle {
            sink: erased_runtime.sink(),
            obs: erased_runtime.observations(),
            status_rx: erased_runtime.status_watch(),
            gate_journal: sven_executors::GateJournal::new(
                Arc::clone(&conv_store_for_handle),
                call_id_to_thread,
            ),
            conv_store: conv_store_for_handle,
            tool_registry: tool_registry_for_handle,
            turn: erased_runtime.turn_scope(),
        };

        let channels = KernelChannels {
            question_rx,
            approval_rx,
        };

        kernel_span.finish(Outcome::Ok);
        Ok((erased_runtime, handle, channels, mcp_manager, mcp_event_rx))
    }

    /// Build a fully-wired [`SessionBundle`] - the natural unit a
    /// [`SessionSupervisor`](crate::supervisor::SessionSupervisor) manages.
    ///
    /// This is a thin convenience wrapper over [`build`](Self::build) that
    /// packages the runtime, handle, channels, and MCP manager into one owned
    /// value.
    ///
    /// # Errors
    ///
    /// Propagates any error from [`build`](Self::build).
    pub async fn build_session(self) -> anyhow::Result<SessionBundle> {
        let (runtime, handle, channels, mcp_manager, mcp_event_rx) = self.build().await?;
        Ok(SessionBundle {
            runtime,
            handle,
            channels,
            mcp_manager,
            mcp_event_rx,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sven_hsm::{Effect, EffectKind, Event, ObservationSink};
    use sven_kernel::EventSink;

    use super::*;

    /// Forwards every effect it receives to a channel so the test can assert
    /// the kernel routed effects to the injected executor.
    struct RecordingExecutor {
        tx: mpsc::UnboundedSender<Effect>,
    }

    #[async_trait::async_trait]
    impl EffectExecutor for RecordingExecutor {
        async fn execute(&mut self, effect: Effect, _sink: &EventSink, _obs: &ObservationSink) {
            let _ = self.tx.send(effect);
        }
    }

    #[tokio::test]
    async fn custom_effect_executor_is_injected_and_receives_effects() {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();

        let (tx, mut rx) = mpsc::unbounded_channel::<Effect>();

        let (runtime, handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(Arc::new(config), "agent")
                .with_effect_executor(Box::new(RecordingExecutor { tx }))
                .build()
                .await
                .expect("runtime should build with a custom executor");

        handle.send_user_message("hello".into()).await;

        // The chat machine reacts to UserMessage with a CallLlm(kind=turn)
        // effect; it must reach the injected executor (skip any earlier
        // init/audit effects).
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut saw_call_llm = false;
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(effect)) => {
                    if effect.kind() == EffectKind::CallLlm {
                        saw_call_llm = true;
                        break;
                    }
                }
                _ => break,
            }
        }
        runtime.abort();
        assert!(
            saw_call_llm,
            "injected custom executor never received the CallLlm effect"
        );
    }

    fn mock_config() -> Config {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        config
    }

    #[tokio::test]
    async fn a_disabled_tool_is_never_registered() {
        let mut config = mock_config();
        config.tools.disabled = vec!["shell".into()];
        let (runtime, handle, ..) = RuntimeBuilder::new(Arc::new(config), "agent")
            .with_builtin_tools(BuiltinTools::Coding)
            .build()
            .await
            .expect("runtime builds");
        let names = handle.tool_registry().names();
        runtime.abort();
        assert!(names.iter().any(|n| n == "read_file"), "{names:?}");
        assert!(!names.iter().any(|n| n == "shell"), "{names:?}");
    }

    #[tokio::test]
    async fn with_an_allow_list_a_session_offers_exactly_those_tools() {
        let mut config = mock_config();
        config.tools.only = Some(vec!["read_file".into(), "not_a_tool".into()]);
        let (runtime, handle, ..) = RuntimeBuilder::new(Arc::new(config), "agent")
            .with_builtin_tools(BuiltinTools::Coding)
            .build()
            .await
            .expect("runtime builds");
        let names = handle.tool_registry().names();
        runtime.abort();
        assert_eq!(names, vec!["read_file".to_string()]);
    }

    #[tokio::test]
    async fn the_configured_round_budget_reaches_the_machine() {
        let mut config = mock_config();
        config.agent.max_tool_rounds = 7;
        let (runtime, ..) = RuntimeBuilder::new(Arc::new(config), "agent")
            .build()
            .await
            .expect("runtime builds");
        let snapshot = runtime.capture().await.expect("runtime is live");
        runtime.abort();
        assert_eq!(
            snapshot.context.fact(sven_machines::MAX_TOOL_ROUNDS_FACT),
            Some(&serde_json::json!(7))
        );
    }

    /// A minimal tool-slot executor: records every effect it receives (there
    /// should only ever be `CallTool`, since the composite routes everything
    /// else elsewhere) and answers with a synthetic `ToolSucceeded` so the
    /// turn loop can continue to its second round.
    struct MockToolExecutor {
        tx: mpsc::UnboundedSender<Effect>,
    }

    #[async_trait::async_trait]
    impl EffectExecutor for MockToolExecutor {
        async fn execute(&mut self, effect: Effect, sink: &EventSink, _obs: &ObservationSink) {
            let Effect::CallTool { call_id, .. } = &effect else {
                let _ = self.tx.send(effect);
                return;
            };
            let call_id = *call_id;
            let _ = self.tx.send(effect);
            let _ = sink
                .emit(Event::ToolSucceeded {
                    call_id,
                    observation: serde_json::Value::String("mock tool ran".into()),
                })
                .await;
        }
    }

    /// `with_tool_executor_override` installs a custom executor as just the
    /// composite's **tool slot** - `CallTool` reaches it, but the rest of the
    /// default composite (turn/user/timer/audit) stays wired, so a
    /// scripted tool-then-text turn still completes its second round.
    #[tokio::test]
    async fn tool_executor_override_owns_call_tool_rest_stays_on_default_composite() {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();

        let (tx, mut rx) = mpsc::unbounded_channel::<Effect>();
        let provider = sven_model_mock::ScriptedMockProvider::tool_then_text(
            "call-1",
            "write_file",
            "{\"path\":\"mock_probe.txt\",\"text\":\"x\",\"append\":false}",
            "done",
        );
        let last_request = provider.last_request.clone();

        let (runtime, handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(Arc::new(config), "agent")
                .with_model_provider(Box::new(provider))
                .with_tool_executor_override(Box::new(|_store, _call_id_to_thread| {
                    Box::new(MockToolExecutor { tx })
                }))
                .build()
                .await
                .expect("runtime should build with a tool-executor override");

        handle.send_user_message("hello".into()).await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let effect = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .ok()
            .flatten();
        assert!(
            matches!(effect, Some(Effect::CallTool { .. })),
            "tool-slot override must receive CallTool, got {effect:?}"
        );

        // The default TurnExecutor is still wired: after the tool result, it
        // sends the continuation call that produces round 2 ("done").
        while tokio::time::Instant::now() < deadline && last_request.lock().unwrap().is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        runtime.abort();
        assert!(
            last_request.lock().unwrap().is_some(),
            "default turn executor never sent the continuation call after the tool result"
        );
    }

    #[tokio::test]
    async fn injected_model_provider_replaces_config_construction() {
        // A config whose provider `from_config` cannot build: if the build
        // succeeds, the injected provider - not the config - was used. This
        // is the seam gateway wrappers hang off, so it must structurally
        // bypass config construction.
        let mut config = Config::default();
        config.model.provider = "no-such-provider".into();
        config.model.name = "ghost".into();
        let config = Arc::new(config);

        assert!(
            RuntimeBuilder::new(Arc::clone(&config), "agent")
                .build()
                .await
                .is_err(),
            "sanity: the config alone must fail provider construction"
        );

        let (runtime, _handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(config, "agent")
                .with_model_provider(Box::new(sven_model_mock::MockProvider))
                .build()
                .await
                .expect("an injected provider must bypass from_config");
        runtime.abort();
    }

    #[tokio::test]
    async fn principal_is_stamped_into_dispatch_audit_records() {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();

        // A recording executor keeps the kernel free of real I/O; the audit
        // trail is written by the pure dispatch engine regardless.
        let (tx, mut rx) = mpsc::unbounded_channel::<Effect>();

        let (runtime, handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(Arc::new(config), "agent")
                .with_principal(sven_hsm::Principal::new("acme", "alice"))
                .with_effect_executor(Box::new(RecordingExecutor { tx }))
                .build()
                .await
                .expect("runtime should build");

        handle.send_user_message("hello".into()).await;

        // Once an effect reaches the executor, the dispatch that produced it
        // has already appended its audit record.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let _ = tokio::time::timeout_at(deadline, rx.recv()).await;

        let audit = runtime.audit_snapshot();
        runtime.abort();
        assert!(!audit.is_empty(), "dispatch must append audit records");
        for record in &audit {
            assert_eq!(record.tenant_id.as_deref(), Some("acme"));
            assert_eq!(record.actor_id.as_deref(), Some("alice"));
        }
    }

    /// `semantic_memory` is registered by default (no opt-in wiring required)
    /// exactly when the `memory` feature is compiled in, with its store kept
    /// below the home the session was given.
    #[tokio::test]
    async fn semantic_memory_is_present_in_the_default_registry_with_memory() {
        let home = tempfile::tempdir().expect("a home directory");
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();

        let (runtime, handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(Arc::new(config), "agent")
                .with_runtime_context(RuntimeContext {
                    memory_home: Some(home.path().to_path_buf()),
                    ..RuntimeContext::empty()
                })
                .build()
                .await
                .expect("runtime should build with the default registry");

        let present = handle.tool_registry().get("semantic_memory").is_some();
        runtime.abort();
        assert_eq!(
            present,
            cfg!(feature = "memory"),
            "semantic_memory is registered exactly when it is compiled in"
        );
    }

    /// Drive one turn through the default composite executor with a scripted
    /// provider and return the exact request it received, so `--no-system`
    /// wiring can be asserted end-to-end (not just at the `PromptContext`
    /// composition level covered by `sven_machines::runtime_context` unit tests).
    async fn first_request_with(runtime_ctx: RuntimeContext) -> sven_model::CompletionRequest {
        first_request_configured(mock_config(), runtime_ctx).await
    }

    async fn first_request_configured(
        config: Config,
        runtime_ctx: RuntimeContext,
    ) -> sven_model::CompletionRequest {
        let provider = sven_model_mock::ScriptedMockProvider::always_text("hi");
        let last_request = provider.last_request.clone();

        let (runtime, handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(Arc::new(config), "agent")
                .with_runtime_context(runtime_ctx)
                .with_model_provider(Box::new(provider))
                .build()
                .await
                .expect("runtime should build");

        handle.send_user_message("hello".into()).await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            if last_request.lock().unwrap().is_some() || tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        runtime.abort();

        let req = last_request
            .lock()
            .unwrap()
            .clone()
            .expect("the model must have received a request");
        req
    }

    /// A project with no embedded-debugging configuration must not pay for
    /// the GDB and large-content tools on every single request.
    ///
    /// `ToolSetProfile::detect` has always decided this -- it checks for
    /// `.gdbinit`/`openocd.cfg`/`debugging/` and picks `Coding` when none is
    /// present -- and was called by nothing but its own unit tests, because
    /// `build()` hard-coded `Full`. Every session on every surface (TUI,
    /// headless, ACP, and every sub-agent) therefore carried `gdb` and
    /// `context`: 4,203 characters of schema, roughly 1,100 tokens, in a
    /// repository that has never run a debugger.
    #[tokio::test]
    async fn a_project_without_gdb_config_does_not_load_the_gdb_tools() {
        let req = first_request_with(RuntimeContext::empty()).await;
        let names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();

        assert!(
            !names.contains(&"gdb"),
            "no .gdbinit here, so no gdb tool: {names:?}"
        );
        assert!(
            !names.contains(&"context"),
            "large-content tools are opt-in too: {names:?}"
        );
        // The point is to drop what is unused, not to break the session.
        for expected in ["read_file", "edit_file", "grep", "shell", "task"] {
            assert!(
                names.contains(&expected),
                "{expected} must survive: {names:?}"
            );
        }
    }

    /// The tool names of the first request of a session with deferred
    /// disclosure and the tools of `edit`.
    async fn deferred_first_tools(edit: impl FnOnce(&mut Config)) -> Vec<String> {
        let mut config = mock_config();
        config.tools.disclosure.mode = sven_tool_registry::Disclosure::Deferred;
        edit(&mut config);
        let req = first_request_configured(config, RuntimeContext::empty()).await;
        req.tools.iter().map(|t| t.name.clone()).collect()
    }

    #[tokio::test]
    async fn preloaded_tools_lead_the_loaded_ones_in_the_first_request() {
        let names = deferred_first_tools(|c| {
            c.tools.preload = vec!["web_fetch".into(), "task".into(), "shell".into()];
        })
        .await;
        let at = |n: &str| names.iter().position(|x| x == n);
        assert!(at("task").is_some(), "{names:?}");
        assert!(at("web_fetch") < at("task"), "config order: {names:?}");
        assert!(
            at("tools") < at("web_fetch"),
            "after the core tools: {names:?}"
        );
        assert_eq!(
            names.iter().filter(|n| *n == "shell").count(),
            1,
            "a core tool named is a no-op: {names:?}"
        );
    }

    /// What a person named in their message is offered in full from the first
    /// request, by the start of its tool names, and what they did not name
    /// stays deferred.
    #[tokio::test]
    async fn tools_a_person_mentioned_are_in_the_first_request_without_a_search() {
        let mut config = mock_config();
        config.tools.disclosure.mode = sven_tool_registry::Disclosure::Deferred;
        let mentioned = sven_tool_api::mentions::MentionedTools::default();
        mentioned.add(["web_fetch"]);
        let mut ctx = RuntimeContext::empty();
        ctx.mentioned_tools = Some(mentioned);
        let req = first_request_configured(config, ctx).await;
        let names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
        assert!(names.contains(&"web_fetch"), "{names:?}");
        assert!(!names.contains(&"task"), "{names:?}");
    }

    #[tokio::test]
    async fn orchestration_plan_offers_plan_tasks_from_the_first_request() {
        let off = deferred_first_tools(|_| {}).await;
        assert!(!off.contains(&"plan_tasks".to_string()), "{off:?}");
        assert!(!off.contains(&"task".to_string()), "{off:?}");

        let plan = deferred_first_tools(|c| {
            c.agent.orchestration = crate::config::Orchestration::Plan;
        })
        .await;
        assert!(plan.contains(&"plan_tasks".to_string()), "{plan:?}");
        assert!(
            !plan.contains(&"task".to_string()),
            "the controller spawns the children; the model needs no `task`: {plan:?}"
        );
    }

    #[tokio::test]
    async fn an_unknown_or_disabled_preload_is_skipped_not_fatal() {
        let names = deferred_first_tools(|c| {
            c.tools.disabled = vec!["task".into()];
            c.tools.preload = vec!["task".into(), "no_such_tool".into(), "web_fetch".into()];
        })
        .await;
        assert!(names.contains(&"web_fetch".to_string()), "{names:?}");
        assert!(!names.contains(&"task".to_string()), "{names:?}");
        assert!(!names.contains(&"no_such_tool".to_string()), "{names:?}");
    }

    #[tokio::test]
    async fn default_session_seeds_a_system_message() {
        let req = first_request_with(RuntimeContext::empty()).await;
        assert_eq!(
            req.messages.first().map(|m| m.role.clone()),
            Some(sven_model::Role::System)
        );
    }

    #[tokio::test]
    async fn no_system_alone_sends_zero_system_messages() {
        let mut ctx = RuntimeContext::empty();
        ctx.no_system = true;
        let req = first_request_with(ctx).await;
        assert!(
            req.messages
                .iter()
                .all(|m| m.role != sven_model::Role::System),
            "--no-system with no override/append must add zero system tokens"
        );
    }

    #[tokio::test]
    async fn no_system_with_override_sends_exactly_the_override() {
        let mut ctx = RuntimeContext::empty();
        ctx.no_system = true;
        ctx.system_prompt_override = Some("Exact prompt.".to_string());
        let req = first_request_with(ctx).await;
        let system_msgs: Vec<_> = req
            .messages
            .iter()
            .filter(|m| m.role == sven_model::Role::System)
            .collect();
        assert_eq!(system_msgs.len(), 1);
        assert_eq!(system_msgs[0].as_text(), Some("Exact prompt."));
    }

    /// Every surface builds its session here, so a configured prompt is the
    /// session's wherever it runs, and one given for this run comes first.
    #[tokio::test]
    async fn a_configured_system_prompt_is_the_sessions() {
        let asked = |given: Option<&str>| {
            let mut ctx = RuntimeContext::empty();
            ctx.system_prompt_override = given.map(str::to_string);
            let mut config = mock_config();
            config.agent.system_prompt = Some("Configured.".into());
            first_request_configured(config, ctx)
        };
        let told = |req: &sven_model::CompletionRequest| {
            let first = req.messages.first().unwrap();
            first.as_text().unwrap().to_string()
        };
        assert_eq!(told(&asked(None).await), "Configured.");
        assert_eq!(told(&asked(Some("Given.")).await), "Given.");
    }

    #[tokio::test]
    async fn default_session_sends_nonempty_tool_schemas() {
        let req = first_request_with(RuntimeContext::empty()).await;
        assert!(
            !req.tools.is_empty(),
            "a default session must advertise its tool set"
        );
    }

    #[tokio::test]
    async fn no_tools_sends_zero_tool_schemas() {
        let mut ctx = RuntimeContext::empty();
        ctx.no_tools = true;
        let req = first_request_with(ctx).await;
        assert!(
            req.tools.is_empty(),
            "--no-tools must send zero tool schemas regardless of mode"
        );
    }

    // The defence-in-depth guarantee - a tool call is refused even if a model
    // somehow attempts one despite seeing no schemas - is covered at the
    // focused unit level in `sven_executors::tool::tests`
    // (`no_tools_refuses_a_call_without_running_the_tool`), which can observe
    // the ToolExecutor's `Event::ToolFailed` output directly instead of
    // racing the kernel's observation bus.
}
