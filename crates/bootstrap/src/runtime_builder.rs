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
//!     .with_mode("chat")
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
use sven_executors::{user::ApprovalRequest, user::UserQuestion, ThreadStore};
use sven_hsm::{Context, Principal, ToolCallId};
use sven_kernel::{DispatchBarrier, EffectExecutor, ErasedRuntime, RuntimeHooks};
use sven_mcp_client::{McpEvent, McpManager};
use sven_model::Message;
use sven_model_drivers::ModelConfig;
use sven_tool_api::PermissionRequester;
use sven_tools_agent::QuestionRequest;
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

impl RuntimeBuilder {
    /// Create a builder with the given configuration.
    ///
    /// `mode` selects the machine from [`crate::mode_registry`] (e.g. `"chat"`
    /// or `"sdlc"`). Defaults to `"chat"` if empty.
    pub fn new(config: Arc<Config>, mode: impl Into<String>) -> Self {
        let mode = {
            let s = mode.into();
            if s.is_empty() {
                "chat".to_string()
            } else {
                s
            }
        };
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
            shared_mcp_manager: None,
            harnesses: Arc::new(sven_harness_runtime::HarnessRegistry::new()),
            machine_override: None,
        }
    }

    /// Runs this session with an explicitly supplied machine instead of one
    /// looked up from the mode registry.
    ///
    /// The machine arrives with its own permission policy: the host that
    /// constructed it answers for what it may do, and no policy is guessed
    /// from the mode name. Everything else - executors, tools, threads,
    /// child spawning - is wired exactly as a mode-registered session. This
    /// is the seam a harness run goes through: the harness machine is an
    /// ordinary kernel machine, assembled by the same builder.
    #[must_use]
    pub fn with_machine(
        mut self,
        machine: Box<dyn sven_hsm::submachine::ErasedMachine>,
        policy: sven_hsm::PermissionPolicy,
    ) -> Self {
        self.machine_override = Some((machine, policy));
        self
    }

    /// Register the named harness documents this session's `delegate` and
    /// `parallel` steps may resolve their children against. A session with
    /// a non-empty registry installs the child spawner, the same one SDLC
    /// sessions use for their task children.
    pub fn with_harnesses(mut self, harnesses: Arc<sven_harness_runtime::HarnessRegistry>) -> Self {
        self.harnesses = harnesses;
        self
    }

    /// Set the interactive [`AgentMode`] for this session.
    ///
    /// The mode narrows the kernel machine's registered permission policy -
    /// a `Plan`/`Research` session never holds `WriteFile`, whatever machine
    /// runs - and seeds the tool registry's mode lock. It does not change
    /// which kernel machine runs (that is the `mode` string passed to
    /// [`new`](Self::new)); `Plan` and `Agent` both drive the reactive
    /// machine.
    pub fn with_agent_mode(mut self, mode: AgentMode) -> Self {
        self.agent_mode = Some(mode);
        self
    }

    /// Reuse an existing, already-connected [`McpManager`] rather than
    /// constructing and connecting a fresh one.
    ///
    /// The manager's background tasks and server connections are assumed to be
    /// already running; `build` skips `connect_all`/`start_background_tasks` and
    /// the MCP-tool wait, and the returned MCP event receiver is a closed stub
    /// (the caller keeps consuming events from the original manager). Used by
    /// interactive frontends to keep one manager alive across session rebuilds.
    pub fn with_mcp_manager(mut self, manager: Arc<McpManager>) -> Self {
        self.shared_mcp_manager = Some(manager);
        self
    }

    /// Set the runtime context (project root, git, CI environment).
    pub fn with_runtime_context(mut self, ctx: RuntimeContext) -> Self {
        self.runtime_ctx = ctx;
        self
    }

    /// Disable interactive OAuth flows for headless/CI/batch runs.
    pub fn with_allow_interactive_oauth(mut self, allow: bool) -> Self {
        self.allow_interactive_oauth = allow;
        self
    }

    /// Marks the configured MCP servers `names` required: the session does
    /// not start until each has connected and offers a tool (within its
    /// timeout), and fails otherwise. For a harness whose steps name their
    /// tools. A name that is not a configured server is ignored.
    #[must_use]
    pub fn with_required_mcp_servers(mut self, names: &[String]) -> Self {
        if names
            .iter()
            .any(|n| self.config.mcp_servers.contains_key(n))
        {
            let config = Arc::make_mut(&mut self.config);
            for name in names {
                if let Some(server) = config.mcp_servers.get_mut(name) {
                    server.required = true;
                }
            }
        }
        self
    }

    /// Wait up to `timeout_ms` ms for MCP tools before building.
    pub fn with_wait_for_mcp_tools(mut self, timeout_ms: u64) -> Self {
        self.wait_for_mcp_tools_ms = if timeout_ms > 0 {
            Some(timeout_ms)
        } else {
            None
        };
        self
    }

    /// Override the model config for this session (instead of `config.model`).
    pub fn with_model_config(mut self, cfg: ModelConfig) -> Self {
        self.model_cfg_override = Some(cfg);
        self
    }

    /// Provide a tool-level question sender so tools can route `ask_user`
    /// calls to the TUI question modal.
    pub fn with_tool_question_tx(mut self, tx: mpsc::Sender<QuestionRequest>) -> Self {
        self.tool_question_tx = Some(tx);
        self
    }

    /// Whether a tool call waits for a person's approval (default
    /// [`ApprovalMode::Auto`]). Under manual approval every call that is not
    /// read-only, its children's included, goes to
    /// [`KernelChannels::approval_rx`] first: a person must answer it.
    #[must_use]
    pub fn with_approval_mode(mut self, mode: ApprovalMode) -> Self {
        self.approval_mode = mode;
        self
    }

    /// With a built-in preset and no question sender, `ask_question` parks
    /// the run instead of answering that no user is available.
    #[must_use]
    pub fn with_parked_questions(mut self) -> Self {
        self.park_questions = true;
        self
    }

    /// Under manual approval, parks the session's own approvals instead of
    /// putting them to [`KernelChannels::approval_rx`]: the run ends with the
    /// approval pending in the kernel's context
    /// ([`Context::pending_approval`](sven_hsm::Context::pending_approval)),
    /// and a later session built from that snapshot decides it by posting
    /// `Event::HumanApproved` or `Event::HumanRejected`. Calls of the
    /// session's children are still asked on the channel: a child does not
    /// outlive the run.
    #[must_use]
    pub fn with_parked_approvals(mut self) -> Self {
        self.park_approvals = true;
        self
    }

    /// Seed the machine's conversation thread with prior history before the
    /// first turn (used when resuming a saved session or switching between
    /// multi-session tabs).
    pub fn with_initial_history(mut self, messages: Vec<Message>) -> Self {
        self.initial_history = messages;
        self
    }

    /// Set a [`PermissionRequester`] that gates tool-call approval via an
    /// external channel (e.g. the ACP `session/request_permission` method).
    ///
    /// When set, the tool registry will call `requester.request_permission()`
    /// before executing any tool that has `ApprovalPolicy::Ask`.
    pub fn with_permission_requester(mut self, requester: Arc<dyn PermissionRequester>) -> Self {
        self.permission_requester = Some(requester);
        self
    }

    /// Keeps a record of every child run that finishes under this session:
    /// its conversation, requests and tool actions, as trajectories. See
    /// [`crate::child_records`].
    pub fn with_child_records(mut self, records: crate::child_records::ChildRecords) -> Self {
        self.child_records = Some(records);
        self
    }

    /// Writes the session's audit log to `path` instead of the default, one
    /// file per project under the user's state directory
    /// (`$XDG_STATE_HOME/sven/audit/`).
    pub fn with_audit_log_path(mut self, path: std::path::PathBuf) -> Self {
        self.audit_log_path = Some(path);
        self
    }

    /// Sampling controls and sampled-token capture for every model request
    /// of the session and of the children it spawns.
    pub fn with_decoding(mut self, decoding: sven_turn::Decoding) -> Self {
        self.decoding = decoding;
        self
    }

    /// Provide the TUI's shared abort slot so the `TurnExecutor` can
    /// be cancelled via the existing `/abort` command.
    ///
    /// The slot is the same `Arc` held in `App::agent.cancel`. Before each
    /// LLM submission the executor stores its cancel sender there; the TUI's
    /// `send_abort_signal()` drops it to interrupt the in-flight call.
    pub fn with_cancel_handle(
        mut self,
        handle: Arc<tokio::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
    ) -> Self {
        self.cancel_handle = Some(handle);
        self
    }

    /// Supply a custom [`EffectExecutor`] that replaces the default
    /// [`CompositeExecutor`](sven_executors::CompositeExecutor) entirely.
    ///
    /// The kernel hands **every** validated effect to `exec`; none of the
    /// default sub-executors (turn/tool/user/timer/audit) are
    /// wired. In particular the [`KernelChannels`] question/approval
    /// receivers will observe closed channels, since the default
    /// `UserExecutor` that feeds them is not installed.
    ///
    /// Intended for embedding sven's kernel with bespoke I/O (e.g. managed
    /// cloud agents) and for tests that assert on emitted effects.
    pub fn with_effect_executor(mut self, exec: Box<dyn EffectExecutor>) -> Self {
        self.effect_executor = Some(exec);
        self
    }

    /// Override only the composite's **tool slot** (`CallTool`), leaving every
    /// other default executor (turn/user/timer/audit) wired.
    ///
    /// Unlike [`Self::with_effect_executor`] - which drops the entire default
    /// composite - this substitutes just the tool executor. The `factory` is
    /// handed the `TurnExecutor`'s shared [`ThreadStore`] and
    /// `call_id → thread` registry so a custom executor can append tool
    /// results to the exact thread the turn engine reads on its continuation
    /// call.
    ///
    /// Ignored when [`Self::with_effect_executor`] is also set (the wholesale
    /// override wins).
    pub fn with_tool_executor_override(mut self, factory: ToolExecutorFactory) -> Self {
        self.tool_executor_override = Some(factory);
        self
    }

    /// Set the [`Principal`] (tenant + actor + roles) the session runs on
    /// behalf of. It is seeded into the kernel [`Context`] so every dispatch
    /// audit record is stamped with the tenant and actor ids.
    pub fn with_principal(mut self, principal: Principal) -> Self {
        self.principal = Some(principal);
        self
    }

    /// Supply the [`sven_model::ModelProvider`] the kernel talks to instead
    /// of letting the builder construct one from config.
    ///
    /// This is the structural seam gateway wrappers hang off: a deployment
    /// builds the config provider itself (`sven_model_drivers::from_config`),
    /// wraps it, and injects the wrapped provider here - no kernel path can
    /// then reach the model unwrapped. Unlike [`Self::with_effect_executor`], all default
    /// executors (turn/tool/user/timer/audit) stay wired.
    pub fn with_model_provider(mut self, provider: Box<dyn sven_model::ModelProvider>) -> Self {
        self.model_provider_override = Some(Arc::from(provider));
        self
    }

    /// Supply a provider that is *shared* with other sessions.
    ///
    /// [`Self::with_model_provider`] hands the builder sole ownership, which
    /// means one provider - and one HTTP client, connection pool and set of
    /// credentials - per session. An engine serving many concurrent agents
    /// wants the opposite: build the provider once and lend it to every
    /// session it constructs.
    pub fn with_shared_model_provider(
        mut self,
        provider: Arc<dyn sven_model::ModelProvider>,
    ) -> Self {
        self.model_provider_override = Some(provider);
        self
    }

    /// Offers providers by role name: a turn that asks for a role is answered
    /// by the provider this returns, and fails when it returns an error.
    pub fn with_model_roles(mut self, roles: sven_turn::ModelResolver) -> Self {
        self.model_roles = Some(roles);
        self
    }

    /// Register tools on top of the built-in set.
    ///
    /// This is how an application gives its agents capabilities the kernel has
    /// never heard of. They are registered after the built-ins and after MCP
    /// tools, so a name collision resolves in the caller's favour.
    pub fn with_extra_tools(mut self, tools: Vec<Arc<dyn sven_tool_api::Tool>>) -> Self {
        self.extra_tools = tools;
        self
    }

    /// Look the mode's machine up in `registry` instead of the default one.
    ///
    /// The extension point for a machine that does not live in this workspace:
    /// a caller builds a registry from [`crate::mode_registry`] (every mode
    /// this build can run), registers its own factory, and passes it here.
    pub fn with_mode_registry(mut self, registry: Arc<sven_machines::ModeRegistry>) -> Self {
        self.mode_registry = Some(registry);
        self
    }

    /// Seed domain facts into the session's context before it starts.
    ///
    /// The kernel keeps a machine's knowledge in `Context::facts`, which is how
    /// a machine is parameterised without teaching the kernel anything about
    /// the domain. A caller that needs a machine to start out knowing something
    /// - the JSON schema a `predict` turn must conform to, say - puts it here.
    ///
    /// Facts seeded this way are applied on top of a resumed snapshot's own
    /// facts, so a caller can re-seed per step without losing what the machine
    /// accumulated.
    pub fn with_context_facts(mut self, facts: serde_json::Map<String, serde_json::Value>) -> Self {
        self.context_facts = facts;
        self
    }

    /// Selects the built-in tools this session registers. Defaults to
    /// [`BuiltinTools::Detect`]; [`BuiltinTools::None`] also connects no MCP
    /// servers, so the session has exactly the tools passed to
    /// [`Self::with_extra_tools`].
    #[must_use]
    pub fn with_builtin_tools(mut self, selection: BuiltinTools) -> Self {
        self.builtin_tools = selection;
        self
    }

    /// Resume the kernel into a previously captured state instead of starting
    /// the machine from scratch.
    ///
    /// This is what makes a session survive being put down: a service can
    /// suspend an agent between requests and rebuild it here without replaying
    /// its event log. The snapshot's context - facts, granted capabilities,
    /// audit trail - becomes the session's initial context.
    ///
    /// Building fails if the mode's machine does not enumerate the snapshot's
    /// state (see `Machine::all_states`).
    pub fn with_kernel_snapshot(mut self, snapshot: sven_hsm::Snapshot) -> Self {
        self.kernel_snapshot = Some(snapshot);
        self
    }

    /// Hold each dispatch's effects until `barrier` lets them run ([`DispatchBarrier`]).
    pub fn with_dispatch_barrier(mut self, barrier: DispatchBarrier) -> Self {
        self.dispatch_barrier = Some(barrier);
        self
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

        // ── Initialise model provider ─────────────────────────────────────────
        let model_cfg = self
            .model_cfg_override
            .clone()
            .unwrap_or(self.config.model.clone());
        // An injected provider (see `with_model_provider`) wins over the
        // config-constructed one - that is how metering/gateway wrappers get
        // between the kernel and the model.
        let model: Arc<dyn sven_model::ModelProvider> = match self.model_provider_override.take() {
            Some(provider) => provider,
            None => crate::model_provider::probed(&model_cfg).await?,
        };

        // ── MCP setup ────────────────────────────────────────────────────────
        let reused_mcp = self.shared_mcp_manager.is_some();
        let (mcp_manager, mcp_event_rx) = crate::mcp_setup::connect(crate::mcp_setup::McpSetup {
            shared: self.shared_mcp_manager.take(),
            no_builtin_tools: self.builtin_tools == BuiltinTools::None
                || profile == crate::RunProfile::Compact,
            servers: &self.config.mcp_servers,
            allow_interactive_oauth: self.allow_interactive_oauth,
            wait_for_tools_ms: self.wait_for_mcp_tools_ms,
        })
        .await?;
        // The server's skills join (once per session), then the configured
        // origins bind every skill the session holds.
        let skills = (&self.runtime_ctx.skills, &self.config.skills);
        crate::connectors::settle_skills(&mcp_manager, skills, !reused_mcp).await;

        // ── Build tool registry ───────────────────────────────────────────────
        // Seed the mode lock from the interactive mode so in-session `/mode`
        // reads and mode-scoped tool views reflect the active mode.
        let mode_lock = Arc::new(tokio::sync::Mutex::new(
            self.agent_mode.unwrap_or(AgentMode::Agent),
        ));
        let (tool_event_tx, tool_event_rx) =
            tokio::sync::mpsc::channel::<sven_tool_api::events::ToolEvent>(64);
        let mut runtime = self.runtime_ctx.to_agent_runtime();
        runtime.append_system_prompt = self.runtime_ctx.append_system_prompt;
        runtime.system_prompt_override = self.runtime_ctx.system_prompt_override;
        runtime.no_system = self.runtime_ctx.no_system;
        runtime.no_tools = self.runtime_ctx.no_tools;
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
        let context = ContextWiring::for_session(
            &self.config,
            root,
            self.kernel_snapshot.as_ref(),
            &mut self.context_facts,
        );
        let decision_notices = tool_event_tx.clone();
        let integration_providers =
            IntegrationProviders::for_session(crate::registry::SessionIntegrations {
                permission_requester: self.permission_requester.clone(),
                approval_mode: self.approval_mode,
                approval_tx: &approval_tx,
                config: &self.config,
                #[cfg(feature = "memory")]
                memory_home: self.runtime_ctx.memory_home.as_deref(),
                near_match: crate::delegation_decision::for_session(&decision, &decision_notices),
                chunks: context.as_ref().map(ContextWiring::session),
                connectors: crate::connectors::provider_for(&self.config, &mcp_manager),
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
            None => sven_tool_registry::ToolRegistry::new(),
        };

        #[cfg(feature = "android")]
        crate::modes::register_mode_tools(
            &self.mode,
            &mut tool_registry,
            self.tool_question_tx.clone(),
            self.park_questions,
        );

        let (deferred, skill_ranker) = crate::decision_ranker::session_rankers(
            &self.config,
            &runtime,
            &mode_lock,
            &decision,
            decision_notices,
        );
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
        );

        if let Some(requester) = self.permission_requester {
            tool_registry.set_permission_requester(requester);
        }

        let ask_question_available = tool_registry.get("ask_question").is_some();
        let tool_registry = Arc::new(tool_registry);
        // Clone for the RuntimeHandle before the registry is moved into the
        // ToolExecutor below (frontends reach it for MCP tool hot-swap).
        let tool_registry_for_handle = Arc::clone(&tool_registry);

        // `tool_event_rx` is forwarded onto the kernel's `ObservationSink` once
        // one exists - see the `spawn_tool_event_forwarder` call below, after
        // `erased_runtime` is spawned. It is *not* dropped here; TurnExecutor
        // does not read `ToolEvent`s itself (only the kernel's own `UiEvent`
        // plane), but several tools (`task`, `todo`, `system`) still report
        // through this side channel - see that function's doc comment for the
        // full history.

        // ── Shared TurnExecutor resources ─────────────────────────────────────
        // Conversation store and call-id registry are shared between TurnExecutor
        // and ToolExecutor so appended tool results can be retrieved per-thread.
        let conv_store = Arc::new(std::sync::Mutex::new(ThreadStore::new()));
        // Clone for the RuntimeHandle before the store is moved into the
        // ToolExecutor below (frontends reach it for history seeding / resume).
        let conv_store_for_handle = Arc::clone(&conv_store);
        // Seed the system message, then prior conversation history, into the
        // thread this mode's machine actually reads, so a fresh, resumed, or
        // piped session sees the full context on its very first turn. Seeding
        // the wrong thread is silent - the machine just starts with nothing -
        // which is why the mapping lives in `sven_machines::mode` next to the
        // registry rather than being assumed here. The SDLC machine uses
        // per-phase threads and simply ignores this seed. Seeding happens before any dispatch, so
        // the append-only cache-safety invariant of the thread is preserved
        // (system → history → new user turn). `build_system_message` returns
        // `None` when `--no-system` was given with no override/append text,
        // in which case no system message is appended at all - zero tokens
        // spent before the first message. `initial_history` never itself
        // contains a system-role message by convention (parsers that seed it
        // strip the system message into `system_prompt_override` instead), so
        // there is no risk of a duplicate.
        if let Some(index) = &discovery_index {
            crate::tool_discovery::fix_index(
                index,
                &tool_registry,
                self.agent_mode.unwrap_or(AgentMode::Agent),
            );
        }
        let seed_thread = sven_machines::mode::primary_thread(&self.mode);
        if let Ok(mut store) = conv_store.lock() {
            let mode = self.agent_mode.unwrap_or(AgentMode::Agent);
            for note in &self.runtime_ctx.tool_prompt_notes {
                if tool_registry.get(&note.tool).is_some() {
                    let appended = runtime.append_system_prompt.get_or_insert_with(String::new);
                    if !appended.is_empty() {
                        appended.push_str("\n\n");
                    }
                    appended.push_str(&note.note);
                }
            }
            if let Some(system_prompt) = runtime.build_system_prompt(mode) {
                store.append_system_prompt(seed_thread, system_prompt);
            }
            for msg in &ContextWiring::seed(&context, &self.config, &self.initial_history) {
                store.append(seed_thread, msg.clone());
            }
        }
        let call_id_to_thread = Arc::new(std::sync::Mutex::new(std::collections::HashMap::<
            ToolCallId,
            (String, String),
        >::new()));
        // A session resumed in the middle of a turn still holds calls the
        // model proposed and nothing has answered - one waiting for a
        // decision, say. Their results and refusals are filed under the
        // model's ids, which only this registry knows.
        if let (Some(snapshot), Ok(store), Ok(mut registry)) = (
            self.kernel_snapshot.as_ref(),
            conv_store.lock(),
            call_id_to_thread.lock(),
        ) {
            let proposed = sven_machines::machines::loop_core::LoopState::load(&snapshot.context);
            registry.extend(store.recover_open_calls(seed_thread, proposed.proposed.values()));
        }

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
            &self.mode,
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
                mentioned_tools: runtime.mentioned_tools.clone(),
            },
        );

        // ── Spawn runtime ─────────────────────────────────────────────────────
        // Seed the parallel-execution flag so the SDLC machine only fans out
        // when a child spawner is actually installed (otherwise it stays
        // single-track and never emits orphaned InstantiateSubmachine effects).
        // A resumed session starts from the snapshotted state and context; a
        // fresh one starts from the machine's initial state and an empty
        // context. Restoring before spawning is what keeps the runtime from
        // re-entering the initial state and re-running completed work.
        let mut machine = machine;
        let mut init_ctx = match self.kernel_snapshot.take() {
            Some(snapshot) => {
                machine.restore_state(&snapshot.state)?;
                snapshot.context
            }
            None => Context::new(),
        };
        // The configured round budget, unless the caller set its own.
        init_ctx.set_fact(
            sven_machines::MAX_TOOL_ROUNDS_FACT,
            serde_json::json!(self.config.agent.max_tool_rounds),
        );
        if let Some(retries) = self.config.agent.transient_retries {
            init_ctx.set_fact(
                sven_machines::TRANSIENT_RETRIES_BUDGET_FACT,
                serde_json::json!(retries),
            );
        }
        if let Some(delay_ms) = self.config.agent.transient_retry_delay_ms {
            init_ctx.set_fact(
                sven_machines::TRANSIENT_RETRY_DELAY_FACT,
                serde_json::json!(delay_ms),
            );
        }
        for (key, value) in std::mem::take(&mut self.context_facts) {
            init_ctx.facts.insert(key, value);
        }
        // What the registry holds is a fact about this session, not a caller
        // preference, so it is set after the caller's facts.
        init_ctx.set_fact(
            sven_machines::ASK_QUESTION_AVAILABLE_FACT,
            serde_json::json!(ask_question_available),
        );
        init_ctx.principal = self.principal.clone();
        if child_spawner.is_some() {
            init_ctx.set_fact("parallel_execution", serde_json::json!(true));
        }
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
            RuntimeBuilder::new(Arc::new(config), "chat")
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
            RuntimeBuilder::new(Arc::new(config), "chat")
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
            RuntimeBuilder::new(Arc::clone(&config), "chat")
                .build()
                .await
                .is_err(),
            "sanity: the config alone must fail provider construction"
        );

        let (runtime, _handle, _channels, _mcp_manager, _mcp_event_rx) =
            RuntimeBuilder::new(config, "chat")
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
            RuntimeBuilder::new(Arc::new(config), "chat")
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
            RuntimeBuilder::new(Arc::new(config), "chat")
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
            RuntimeBuilder::new(Arc::new(config), "chat")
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
