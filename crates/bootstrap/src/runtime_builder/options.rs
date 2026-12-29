// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for assembling agent runtimes from
// configuration for its clients. If your team needs expertise in embedding
// agent kernels then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The builder's options: each `with_*` method records one choice of the host
//! that [`RuntimeBuilder::build`] later wires into the runtime.

use super::*;

impl RuntimeBuilder {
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
    /// a non-empty registry installs the child spawner.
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
    /// Gives the session's `loop` tool the conversation's loop to work on
    /// (SL-SPEC-014 PRO-6).
    #[must_use]
    pub fn with_conversation_loop(
        mut self,
        port: Arc<dyn crate::loop_tool::ConversationLoop>,
    ) -> Self {
        self.conversation_loop = Some(port);
        self
    }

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
    /// handed the `TurnExecutor`'s shared [`ThreadStore`](sven_executors::ThreadStore) and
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
    /// behalf of. It is seeded into the kernel [`Context`](sven_hsm::Context) so every dispatch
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
}
