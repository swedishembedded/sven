// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Centralised tool-registry builder.
//!
//! All callers (CI runner, conversation runner, TUI, sub-agents) use
//! `build_tool_registry` with the appropriate [`ToolSetProfile`] instead of
//! each inlining their own registration loop.
//!
//! ## Tool consolidation
//!
//! The registry exposes a small set of compound tools (e.g. one `gdb` tool
//! with an action parameter) rather than one tool per operation. This
//! reduces the model's decision surface, cuts input token cost, and keeps
//! the Anthropic prefix-cache stable across turns.
//!
//! Individual tools (`gdb_start_server`, `buf_read`, etc.) remain Rust types
//! for testing and internal use but are not registered as separate entries
//! in the tool registry.

use std::sync::Arc;

use tokio::sync::{mpsc, Mutex};

use crate::Config;
use sven_chunks::EXPAND_TOOL_NAME;
use sven_model::ModelProvider;
use sven_tool_api::events::{TodoItem, ToolEvent};
use sven_tool_api::PathScope;
use sven_tool_registry::ToolRegistry;
use sven_tools_agent::{
    ModelCatalogEntry, SetGoalTool, SkillTool, SystemTool, TodoTool, UpdateGoalTool,
};
use sven_tools_ctx::{ChunkExpandTool, ChunkExpander, ContextStore};
#[cfg(feature = "media")]
use sven_tools_fs::AttachFileTool;
use sven_tools_fs::{
    EditFileTool, FindFileTool, HarnessEditTool, HarnessReadTool, OutputBufferStore, ReadFileTool,
    WriteTool,
};
use sven_tools_media::consent::SharingConsent;

use crate::questions::register_ask_question;
use crate::questions::terminal_consent;
use sven_tools_web::GrepTool;
use sven_vocab::AgentMode;

use sven_turn::AgentRuntimeContext;

use crate::context::{Questions, ToolSetProfile};
use crate::context_tool::ContextTool;
use crate::task_tool::{ChildApprover, TaskTool};

mod completion;
mod detached;
mod documents;
pub(crate) use completion::{complete, Completion, DeferredDisclosure};
pub use detached::{build_cli_tool_registry, detached_tool_registry};

// ── Integration tool providers ────────────────────────────────────────────────

/// Optional services the host provides to tools.
///
/// All fields are optional; a tool that needs one is registered only when it
/// is set, and a tool that can use one works without it.
#[derive(Default)]
pub struct IntegrationProviders {
    /// Semantic memory store for the `semantic_memory` tool.
    #[cfg(feature = "memory")]
    pub memory_store: Option<Arc<dyn sven_memory_api::MemoryStore>>,
    /// Who answers a `task` sub-agent's permission requests that the
    /// session's policy does not allow outright: the host's requester, or the
    /// session's own approval gate. Without one they are refused.
    pub approver: Option<ChildApprover>,
    /// The session's approval mode, which its `task` sub-agents are held to.
    pub approval_mode: sven_vocab::ApprovalMode,
    /// The session's chunk store, when addressable context is on: the
    /// `context` tool then expands the references a shortened result carries.
    pub chunks: Option<Arc<sven_executors::ChunkSession>>,
    /// The chunk store of the session that delegated to this one, opened
    /// read-only (`context.evidence_store`): a sub-agent briefed with chunks
    /// expands them from it.
    pub(crate) shared_evidence: Option<crate::evidence_share::SharedEvidence>,
    /// Tells `task` whether two near-identical read-only goals are the same
    /// (`decision.features.delegation`); without one they launch separately.
    pub(crate) near_match: Option<Arc<dyn crate::task_tool::NearMatch>>,
    /// Where the session's `connector_find` and `connector_auth` get their
    /// answers; the pair is offered only when it is set.
    pub connectors: Option<Arc<dyn sven_mcp_client::connect::ConnectorProvider>>,
}

/// What a session's integrations are opened from.
pub(crate) struct SessionIntegrations<'a> {
    pub permission_requester: Option<Arc<dyn sven_tool_api::PermissionRequester>>,
    pub approval_mode: sven_vocab::ApprovalMode,
    /// The session's own approval gate, which `task` sub-agents reach when no
    /// requester was brought.
    pub approval_tx: &'a mpsc::Sender<sven_executors::user::ApprovalRequest>,
    pub config: &'a Config,
    /// The home the session's memory store lives below, if it has one.
    #[cfg(feature = "memory")]
    pub memory_home: Option<&'a std::path::Path>,
    pub(crate) near_match: Option<Arc<dyn crate::task_tool::NearMatch>>,
    pub chunks: Option<Arc<sven_executors::ChunkSession>>,
    pub connectors: Option<Arc<dyn sven_mcp_client::connect::ConnectorProvider>>,
}

impl IntegrationProviders {
    /// The integrations of a session. Semantic memory is opened here, the one
    /// real assembly point every surface goes through, so it is on without
    /// any surface opting in.
    pub(crate) async fn for_session(session: SessionIntegrations<'_>) -> Self {
        Self {
            #[cfg(feature = "memory")]
            memory_store: open_memory_store(session.memory_home).await,
            approver: ChildApprover::for_session(
                session.permission_requester,
                session.approval_mode,
                session.approval_tx,
                &session.config.tools,
            ),
            approval_mode: session.approval_mode,
            chunks: session.chunks,
            shared_evidence: shared_evidence(session.config),
            near_match: session.near_match,
            connectors: session.connectors,
        }
    }

    /// The expansion the session's tools offer: of its own chunks when
    /// addressable context is on, and of the delegating session's snapshot
    /// when it was briefed with one.
    fn expander(&self) -> Option<ChunkExpander> {
        let own = self
            .chunks
            .as_ref()
            .map(|c| ChunkExpander::new(c.store().clone(), c.probe()));
        match (own, &self.shared_evidence) {
            (Some(own), Some(shared)) => Some(own.with_snapshot(shared.store.clone())),
            (None, Some(shared)) => Some(ChunkExpander::new(
                shared.store.clone(),
                Arc::clone(&shared.probe),
            )),
            (own, None) => own,
        }
    }
}

/// The delegating session's store, when this session was started with one.
/// A store that cannot be opened is logged: the child then works from the
/// brief's own text, and an expansion of a shared id says the chunk is unknown.
fn shared_evidence(config: &Config) -> Option<crate::evidence_share::SharedEvidence> {
    let dir = config.context.evidence_store.as_deref()?;
    match crate::evidence_share::SharedEvidence::open(dir) {
        Ok(shared) => Some(shared),
        Err(e) => {
            tracing::warn!(error = %e, "the delegating session's chunk store could not be opened");
            None
        }
    }
}

/// The memory store (SQLite) for the `semantic_memory` tool, kept below `home`.
///
/// Without a home the session has no store and the tool is not offered: nothing
/// is looked up and nothing is created.
///
/// The rows of the store that predates the memory contract move into the
/// personal space on the first open; later opens find nothing to move. Opening
/// fails only on a broken on-disk state (permissions, corruption, a newer
/// schema). That is not fatal to the session: the tool is left unregistered
/// and the reason logged, exactly like a missing MCP tool.
#[cfg(feature = "memory")]
pub(crate) async fn open_memory_store(
    home: Option<&std::path::Path>,
) -> Option<Arc<dyn sven_memory_api::MemoryStore>> {
    let home = home?;
    let opened = async {
        let store = sven_memory_sqlite::SqliteMemory::open_in_home(Some(home))?;
        let moved = store
            .import_legacy(&sven_memory_api::SpaceId::new(sven_memory::PERSONAL_SPACE))
            .await?;
        if moved.imported > 0 || moved.kept > 0 {
            tracing::info!(
                imported = moved.imported,
                kept = moved.kept,
                "moved the previous memory store's rows into the personal space"
            );
        }
        Ok::<_, sven_memory_api::MemoryError>(store)
    }
    .await;
    match opened {
        Ok(store) => Some(Arc::new(store)),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "failed to open semantic memory store; semantic_memory tool will not be registered"
            );
            None
        }
    }
}

/// Converts the served models into the slice-of-fields `SystemTool`'s
/// `switch_model` fuzzy search needs, without giving `sven-tools-agent` a direct
/// dependency on `sven-model` for the sake of one tool's lookup.
fn model_catalog_for_tools() -> Vec<ModelCatalogEntry> {
    sven_model::catalog::served_models()
        .into_iter()
        .map(|e| ModelCatalogEntry {
            id: e.id,
            name: e.name,
            provider: e.provider,
        })
        .collect()
}

/// Build a [`ToolRegistry`] populated according to the given `profile`.
///
/// This is the single canonical place where tools are wired up.
///
/// ### Shared-state parameters
///
/// * `mode_lock` - shared with the kernel; `SystemTool` holds a clone so
///   that mode changes are immediately visible to the running turn.
/// * `tool_event_tx` - the sending half of the channel whose receiving end is
///   drained by the kernel's tool executor. `TodoTool` / `SystemTool` send
///   events here.
///
/// The `buffer_store` is bundled inside the `profile` variants that need it
/// (`Full`, `Coding`, `SubAgent`).
///
/// Pass `integrations` to register the memory tools. All fields are
/// optional; only providers that are `Some` get registered.
pub fn build_tool_registry(
    cfg: &Config,
    model: Arc<dyn ModelProvider>,
    profile: ToolSetProfile,
    mode_lock: Arc<Mutex<AgentMode>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    sub_agent_runtime: AgentRuntimeContext,
) -> ToolRegistry {
    build_tool_registry_with_integrations(
        cfg,
        model,
        profile,
        mode_lock,
        tool_event_tx,
        sub_agent_runtime,
        IntegrationProviders::default(),
    )
}

/// Build a [`ToolRegistry`] with optional integration tool providers.
///
/// This is the extended version of [`build_tool_registry`] that also registers
/// the memory integration tools when providers are supplied.
pub fn build_tool_registry_with_integrations(
    cfg: &Config,
    model: Arc<dyn ModelProvider>,
    profile: ToolSetProfile,
    mode_lock: Arc<Mutex<AgentMode>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    sub_agent_runtime: AgentRuntimeContext,
    integrations: IntegrationProviders,
) -> ToolRegistry {
    let mut reg = match profile {
        ToolSetProfile::Full {
            questions,
            todos,
            buffer_store,
        } => build_profile_full(FullProfileParams {
            cfg,
            model: Some(model),
            mode_lock,
            questions,
            todos,
            tool_event_tx,
            runtime: &sub_agent_runtime,
            buffer_store,
            include_gdb_context: true,
            approver: integrations.approver.clone(),
            approval_mode: integrations.approval_mode,
            expansion: integrations.expander(),
            chunks: integrations.chunks.clone(),
            near_match: integrations.near_match.clone(),
            connectors: integrations.connectors.clone(),
        }),
        ToolSetProfile::Coding {
            questions,
            todos,
            buffer_store,
        } => build_profile_full(FullProfileParams {
            cfg,
            model: Some(model),
            mode_lock,
            questions,
            todos,
            tool_event_tx,
            runtime: &sub_agent_runtime,
            buffer_store,
            include_gdb_context: false,
            approver: integrations.approver.clone(),
            approval_mode: integrations.approval_mode,
            expansion: integrations.expander(),
            chunks: integrations.chunks.clone(),
            near_match: integrations.near_match.clone(),
            connectors: integrations.connectors.clone(),
        }),
        ToolSetProfile::Research { questions, todos } => build_profile_research(
            cfg,
            mode_lock,
            questions,
            todos,
            tool_event_tx,
            &sub_agent_runtime,
            &integrations,
        ),
        ToolSetProfile::SubAgent {
            todos,
            buffer_store,
        } => build_profile_subagent(
            cfg,
            model,
            mode_lock,
            todos,
            tool_event_tx,
            &sub_agent_runtime,
            buffer_store,
        ),
    };

    // A profile without the full `context` tool still has to answer the
    // references a shortened result carries.
    if let Some(expander) = integrations.expander() {
        if reg.get(EXPAND_TOOL_NAME).is_none() {
            reg.register(ChunkExpandTool::new(expander));
        }
    }

    // Register integration tools if providers are available.
    register_integration_tools(&mut reg, integrations);

    reg
}

/// Register integration tools into an existing registry based on available providers.
fn register_integration_tools(_reg: &mut ToolRegistry, _providers: IntegrationProviders) {
    // `memory` is a feature (see this crate's Cargo.toml) so a `minimal`
    // build can exclude `rusqlite` while every other build keeps semantic
    // memory on by default.
    #[cfg(feature = "memory")]
    {
        if let Some(store) = _providers.memory_store {
            _reg.register(sven_memory::SemanticMemoryTool::personal(store));
        }
    }
}

/// The `system` tool for a session that starts in `mode_lock`'s mode: it may
/// switch only to modes within that mode's authority, and manages MCP
/// servers only when `manages_mcp` (never in a read-only or sub-agent
/// session).
fn system_tool(
    mode_lock: Arc<Mutex<AgentMode>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    manages_mcp: bool,
) -> SystemTool {
    // The lock was just created with the session's starting mode, so nobody
    // else holds it. Should someone, the start is unknown and no switch is
    // allowed: any mode assumed in its place could be wider.
    let allowed = mode_lock.try_lock().map_or_else(
        |_| Vec::new(),
        |start| crate::mode_policy::modes_within(*start),
    );
    let tool = SystemTool::new(mode_lock, tool_event_tx, model_catalog_for_tools())
        .with_allowed_modes(allowed);
    if manages_mcp {
        tool
    } else {
        tool.without_mcp_management()
    }
}

/// The tools that keep the session's own state: its todo list, and the
/// goal the model reports on or sets when asked.
fn register_session_tools(
    reg: &mut ToolRegistry,
    todos: Arc<Mutex<Vec<TodoItem>>>,
    events: mpsc::Sender<ToolEvent>,
) {
    reg.register(TodoTool::new(todos, events));
    reg.register(UpdateGoalTool);
    reg.register(SetGoalTool);
}

/// The person's sub-agent policy of a session: its tool registered, and the
/// policy returned for the session's `task` tool to enforce.
fn register_subagent_policy(reg: &mut ToolRegistry) -> Arc<crate::task_tool::SessionSubagents> {
    let subagents = Arc::new(crate::task_tool::SessionSubagents::default());
    reg.register(crate::task_tool::SetSubagentPolicyTool::new(Arc::clone(
        &subagents,
    )));
    subagents
}

/// Parameters shared by the Full and Coding profile builders.
struct FullProfileParams<'a> {
    cfg: &'a Config,
    /// The session's live model; `None` for a direct call with no session
    /// behind it (`sven tool`).
    model: Option<Arc<dyn ModelProvider>>,
    mode_lock: Arc<Mutex<AgentMode>>,
    questions: Questions,
    todos: Arc<Mutex<Vec<TodoItem>>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    runtime: &'a AgentRuntimeContext,
    buffer_store: Arc<Mutex<OutputBufferStore>>,
    include_gdb_context: bool,
    approver: Option<ChildApprover>,
    approval_mode: sven_vocab::ApprovalMode,
    expansion: Option<ChunkExpander>,
    chunks: Option<Arc<sven_executors::ChunkSession>>,
    near_match: Option<Arc<dyn crate::task_tool::NearMatch>>,
    connectors: Option<Arc<dyn sven_mcp_client::connect::ConnectorProvider>>,
}

/// Full and Coding profiles share the same builder; `include_gdb_context`
/// controls whether GDB and context tools are included.
fn build_profile_full(p: FullProfileParams<'_>) -> ToolRegistry {
    let mut reg = ToolRegistry::new();
    // A direct call has no `task` to read a buffer back with.
    let buffers_readable = p.model.is_some();

    // What sub-agents are told to run on: resolvable by a child process
    // loading the same config (a named provider stays named).
    let model_id = p.cfg.model_reference();
    // Confined: no MCP edits (a server is a command outside the confinement).
    reg.register(system_tool(
        Arc::clone(&p.mode_lock),
        p.tool_event_tx.clone(),
        p.cfg.tools.confine.is_none(),
    ));

    register_base_tools(
        &mut reg,
        BaseTools {
            cfg: p.cfg,
            model: p.model,
            tool_event_tx: p.tool_event_tx.clone(),
            runtime: p.runtime,
            buffer_store: Arc::clone(&p.buffer_store),
            buffers_readable,
            include_full: p.include_gdb_context,
            expansion: p.expansion,
            consent: terminal_consent(&p.questions),
        },
    );

    crate::connector_tools::register(&mut reg, p.connectors, &p.questions);
    register_ask_question(&mut reg, p.questions);
    register_session_tools(&mut reg, p.todos, p.tool_event_tx.clone());

    // A delegated child is a whole sven process; where commands are confined it
    // is started inside the same confinement (`TaskTool::with_confinement`).
    let subagents = register_subagent_policy(&mut reg);
    let task = Arc::new(TaskTool::for_session(
        p.cfg,
        crate::task_tool::SessionTaskParts {
            buffer_store: Arc::clone(&p.buffer_store),
            tool_event_tx: p.tool_event_tx,
            model: model_id,
            agents: p.runtime.agents.clone(),
            parent_mode: Arc::clone(&p.mode_lock),
            scope: p.runtime.path_scope.clone(),
            chunks: p.chunks,
            near_match: p.near_match,
            approver: p.approver,
            approval_mode: p.approval_mode,
            subagents,
            host_slots: p.runtime.subagent_slots.clone(),
        },
    ));
    crate::task_tool::orchestrate::register(&mut reg, task, p.cfg, &p.runtime.path_scope);

    reg
}

/// Research profile: read-only tools; `task` may delegate only to read-only
/// children (the tool enforces the ceiling against the live mode).
fn build_profile_research(
    cfg: &Config,
    mode_lock: Arc<Mutex<AgentMode>>,
    questions: Questions,
    todos: Arc<Mutex<Vec<TodoItem>>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    runtime: &AgentRuntimeContext,
    integrations: &IntegrationProviders,
) -> ToolRegistry {
    let mut reg = ToolRegistry::new();

    // Read-only file tools only.
    let confined = cfg.tools.confine.is_some();
    let paths = &runtime.path_scope;
    if let Some(scope) = tool_scope(cfg, paths) {
        reg.register(ReadFileTool::new(scope));
    }
    if !confined {
        reg.register(FindFileTool::new(paths.clone()));
        reg.register(GrepTool::new(paths.clone()));
    }
    reg.register(cfg.tools.web.fetch_tool());
    reg.register(cfg.web_search_tool());
    reg.register(cfg.tools.memory.tool(runtime.knowledge.clone()));
    reg.register(SkillTool::new(runtime.skills.clone()).hiding_locations(cfg.tools.hide_locations));
    reg.register(system_tool(
        Arc::clone(&mode_lock),
        tool_event_tx.clone(),
        false,
    ));

    register_ask_question(&mut reg, questions);
    register_session_tools(&mut reg, todos, tool_event_tx.clone());
    let subagents = register_subagent_policy(&mut reg);
    reg.register(TaskTool::for_session(
        cfg,
        crate::task_tool::SessionTaskParts {
            buffer_store: Arc::new(Mutex::new(OutputBufferStore::new())),
            tool_event_tx,
            model: cfg.model_reference(),
            agents: runtime.agents.clone(),
            parent_mode: mode_lock,
            scope: paths.clone(),
            chunks: integrations.chunks.clone(),
            near_match: integrations.near_match.clone(),
            approver: integrations.approver.clone(),
            approval_mode: integrations.approval_mode,
            subagents,
            host_slots: runtime.subagent_slots.clone(),
        },
    ));

    reg
}

/// SubAgent profile: Coding minus ask_question minus task.
fn build_profile_subagent(
    cfg: &Config,
    model: Arc<dyn ModelProvider>,
    mode_lock: Arc<Mutex<AgentMode>>,
    todos: Arc<Mutex<Vec<TodoItem>>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    runtime: &AgentRuntimeContext,
    buffer_store: Arc<Mutex<OutputBufferStore>>,
) -> ToolRegistry {
    let mut reg = ToolRegistry::new();
    reg.register(system_tool(
        Arc::clone(&mode_lock),
        tool_event_tx.clone(),
        false,
    ));

    register_base_tools(
        &mut reg,
        BaseTools {
            cfg,
            model: Some(model),
            tool_event_tx: tool_event_tx.clone(),
            runtime,
            buffer_store,
            buffers_readable: false, // No `task` tool to read them with
            include_full: false,     // No GDB/context in sub-agents
            expansion: None,
            consent: None, // Sub-agents run headless.
        },
    );

    // ask_question omitted: sub-agents run headless.
    // TaskTool omitted: prevent unbounded nesting.
    reg.register(TodoTool::new(todos, tool_event_tx));

    reg
}

/// What [`register_base_tools`] registers the shared tool set from.
struct BaseTools<'a> {
    cfg: &'a Config,
    /// The session's live model; `None` for a direct call with no session
    /// behind it, whose shell runs no background jobs (nothing outlives the
    /// call) and whose `attach_file` assumes nothing of a model.
    model: Option<Arc<dyn ModelProvider>>,
    tool_event_tx: mpsc::Sender<ToolEvent>,
    runtime: &'a AgentRuntimeContext,
    buffer_store: Arc<Mutex<OutputBufferStore>>,
    /// Whether `task` can read buffers back, so `shell` names its buffer.
    buffers_readable: bool,
    include_full: bool,
    /// Lets the `context` tool expand shortened results; only the Full
    /// profile has that tool.
    expansion: Option<ChunkExpander>,
    /// Who `run_model` asks before a model that may keep data runs; only a
    /// session someone answers has one.
    consent: Option<Arc<dyn SharingConsent>>,
}

/// Register the lean consolidated tool set shared by agent profiles.
///
/// `include_full` controls whether the GDB and context tools are included;
/// the media tools come with `tools.media.offered` (sven's own sessions, which
/// may spend this machine's sign-in), whatever the profile.
/// SubAgent uses the slimmer set (no GDB, no context) since sub-agents
/// typically perform focused coding/research tasks.
fn register_base_tools(reg: &mut ToolRegistry, params: BaseTools<'_>) {
    let BaseTools {
        cfg,
        model,
        tool_event_tx,
        runtime,
        buffer_store,
        buffers_readable,
        include_full,
        expansion,
        consent,
    } = params;
    // ── File I/O ─────────────────────────────────────────────────────────────
    // read_file already handles images (auto-detected by extension). Every
    // path-taking tool resolves through the session's scope.
    //
    // Where the shell's commands are confined (a served run), a confined
    // process can still rearrange the workspace while these tools run. The
    // tools that open a file (read, write, edit) do so through a race-free
    // scope. Those that hand a path to a library, a walker or another
    // process cannot, so they are not offered there: find_file, grep,
    // attach_file, the context tool and gdb. The document tools read and
    // write through the scope and give the converter private copies.
    let confined = cfg.tools.confine.is_some();
    let paths = &runtime.path_scope;
    if let Some(scope) = tool_scope(cfg, paths) {
        reg.register(ReadFileTool::new(scope.clone()));
        reg.register(WriteTool::new(scope.clone()));
        // A harness workflow is changed by key path in one validated call
        // (the loop edit operation), never by rewriting the whole file.
        reg.register_with_display(HarnessReadTool::new(scope.clone()));
        reg.register_with_display(HarnessEditTool::new(scope.clone()));
        reg.register_with_display(EditFileTool::new(scope));
    }
    if !confined {
        reg.register(FindFileTool::new(paths.clone()));
    }

    // ── Documents and sharing files with the person ──────────────────────────
    documents::register_document_tools(reg, cfg, runtime, paths, &tool_event_tx);

    // ── Multimodal attachments ───────────────────────────────────────────────
    // attach_file needs the live model to decide whether audio can be sent
    // natively or must be transcribed, so clone the Arc before `model` is
    // moved into the context tool below. Only in a build that decodes media.
    #[cfg(feature = "media")]
    if !confined {
        let mut attach =
            AttachFileTool::new(model.clone(), cfg.tools.asr.clone()).with_scope(paths.clone());
        // A file of the conversation, named by handle, is fetched from the
        // service that keeps it into the working directory first.
        if let Some((endpoint, config)) = cfg.media_endpoint() {
            attach = attach.with_fetcher(Arc::new(documents::ServiceFiles {
                endpoint,
                config,
                workdir: paths.root().map_or_else(
                    || std::path::PathBuf::from("."),
                    std::path::Path::to_path_buf,
                ),
            }));
        }
        reg.register(attach);
    }

    // ── Search ────────────────────────────────────────────────────────────────
    // grep now supports whole_project=true (replaces search_codebase).
    if !confined {
        reg.register(GrepTool::new(paths.clone()));
    }

    // ── Shell ─────────────────────────────────────────────────────────────────
    // shell covers: run commands, delete files, list dirs, run linters. The
    // scope sets where a command starts, not what it may touch. Its output
    // goes to the session's buffer store, where the model reads what a result
    // left out.
    // Its background commands run as jobs of the session's table (its owner's,
    // so they outlive a rebuild of these tools), listed and stopped by `jobs`;
    // a direct call runs none, since nothing outlives it.
    let mut shell = cfg
        .tools
        .shell_tool(paths.clone())
        .with_tmpdir(runtime.scratch_dir.clone())
        .with_buffers(Arc::clone(&buffer_store), buffers_readable);
    if model.is_some() {
        let jobs = runtime
            .background_jobs
            .clone()
            .unwrap_or_else(|| Arc::new(sven_tool_api::jobs::JobTable::new()));
        reg.register(sven_tools_exec::JobsTool::new(
            Arc::clone(&jobs),
            buffer_store,
        ));
        shell = shell.with_jobs(jobs);
    }
    reg.register(shell);

    // ── Web ───────────────────────────────────────────────────────────────────
    reg.register(cfg.tools.web.fetch_tool());
    reg.register(cfg.tools.web.http_request_tool());
    reg.register(cfg.web_search_tool());

    // ── Media (models of every modality) ─────────────────────────────────────
    // Outputs belong to the session's conversation of the sven service, or
    // land in the working directory, where clips can always be joined.
    // Running a model spends the key of the configured provider (by default
    // this machine's sven sign-in), so only sven's own sessions get it that
    // way: an embedding host or a harness run, which may run for someone
    // else, gets generation only by registering it with a key of its own.
    let workdir = paths.root().map_or_else(
        || std::path::PathBuf::from("."),
        std::path::Path::to_path_buf,
    );
    if !confined {
        reg.register(sven_tools_media::JoinVideosTool::new(workdir.clone()));
    }
    if let Some((models, schema, run_model)) = cfg
        .tools
        .media
        .offered
        .then(|| cfg.media_tools(workdir))
        .flatten()
    {
        reg.register(models);
        reg.register(schema);
        reg.register(run_model.with_consent(consent));
    }

    // ── Memory (KV + project knowledge) ──────────────────────────────────────
    // Compound tool: set|get|delete|list|search_knowledge|list_knowledge
    reg.register(cfg.tools.memory.tool(runtime.knowledge.clone()));

    // ── Skills ────────────────────────────────────────────────────────────────
    reg.register(SkillTool::new(runtime.skills.clone()).hiding_locations(cfg.tools.hide_locations));

    // ── Context and GDB (Full profile only) ──────────────────────────────────
    if include_full && !confined {
        // Compound context tool: open|read|grep|query|reduce; its queries
        // ask the live model.
        if let Some(model) = model {
            let context_store = Arc::new(Mutex::new(ContextStore::new()));
            let context = ContextTool::new(
                context_store,
                model,
                &cfg.tools.context,
                cfg.agent.turn_limits(),
                Some(tool_event_tx),
            )
            .with_scope(paths.clone());
            reg.register(match expansion {
                Some(expander) => context.with_expansion(expander),
                None => context,
            });
        }

        // Compound GDB tool: start_server|connect|command|interrupt|wait_stopped|status|stop
        // GDB tools use Unix signal APIs and are only available on Unix platforms.
        #[cfg(all(unix, feature = "gdb"))]
        sven_tools_gdb::register(reg, &cfg.tools.gdb, cfg.tools.policy(), paths.clone());
    } else {
        // Suppress the unused warnings for what only those tools take.
        let _ = (tool_event_tx, expansion, model);
    }
}

/// The scope the file tools that open files are built with. Where the shell's
/// commands are confined (a served run) the scope is race-free; if it cannot
/// be made so, `None`: those tools are not offered rather than offered with
/// a window the confinement exists to close.
fn tool_scope(cfg: &Config, scope: &PathScope) -> Option<PathScope> {
    if cfg.tools.confine.is_none() {
        return Some(scope.clone());
    }
    match scope.clone().race_free() {
        Ok(scope) => Some(scope),
        Err(e) => {
            tracing::error!("file tools are not offered: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {

    /// A session started with the delegating session's store offers `context`
    /// expansion of it even though its own addressable context is off.
    #[test]
    fn a_briefed_session_expands_the_delegating_stores_chunks() {
        use sven_chunks::{
            ChunkDraft, ChunkKind, ChunkStore, Lifetime, Provenance, Sensitivity, StoreLimits,
        };
        let root = tempfile::tempdir().unwrap();
        let dir = root
            .path()
            .join(".sven/context/0b9cdb5e-7d0e-4f0e-9d6e-0d3f6a1c2b4a");
        let id = ChunkStore::open(&dir, StoreLimits::default())
            .unwrap()
            .put(
                "parent evidence\n",
                ChunkDraft {
                    kind: ChunkKind::CommandOutput,
                    provenance: Provenance {
                        source_tool: "shell".into(),
                        args_digest: String::new(),
                        path: None,
                        source_version: None,
                        turn: 1,
                    },
                    priority: 0,
                    sensitivity: Sensitivity::Internal,
                    lifetime: Lifetime::Session,
                    pinned: false,
                    failure: false,
                },
            )
            .unwrap()
            .chunk
            .id;
        let mut cfg = Config::default();
        cfg.context.evidence_store = Some(dir);
        assert!(IntegrationProviders::default().expander().is_none());
        let providers = IntegrationProviders {
            shared_evidence: shared_evidence(&cfg),
            ..IntegrationProviders::default()
        };
        let out = providers
            .expander()
            .expect("the snapshot is offered")
            .expand(&sven_tool_api::tool::ToolCall {
                id: "c".into(),
                name: "context".into(),
                args: serde_json::json!({"action": "expand", "chunk": id.to_string()}),
            });
        assert!(
            !out.is_error && out.content.contains("parent evidence"),
            "{}",
            out.content
        );
    }

    use super::*;
    use sven_model_mock::MockProvider;

    /// The `system` tool reads the session's starting mode to bound its mode
    /// switches; if it cannot, it allows none rather than guessing a mode.
    #[tokio::test]
    async fn a_system_tool_that_cannot_read_the_start_mode_switches_to_nothing() {
        use sven_tool_api::Tool as _;
        let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
        let mode_lock = Arc::new(Mutex::new(AgentMode::Research));
        let held = Arc::clone(&mode_lock);
        let guard = held.lock().await;
        let tool = system_tool(Arc::clone(&mode_lock), tx, false);
        drop(guard);
        for mode in ["agent", "research"] {
            let out = tool
                .execute(&sven_tool_api::ToolCall {
                    id: "c".into(),
                    name: "system".into(),
                    args: serde_json::json!({"action": "switch_mode", "mode": mode}),
                })
                .await;
            assert!(out.is_error, "{mode}: {}", out.content);
        }
        assert_eq!(*mode_lock.lock().await, AgentMode::Research);
    }

    /// Every tool the agent is offered, with its description.
    fn agent_tools() -> Vec<(String, String, serde_json::Value)> {
        let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
        // As sven's own session: its tool set detected, not a host's preset.
        let mut cfg = Config::default();
        cfg.tools.media.offered = true;
        let reg = build_tool_registry(
            &cfg,
            Arc::new(MockProvider),
            ToolSetProfile::Full {
                questions: Questions::Unavailable,
                todos: Arc::new(Mutex::new(Vec::new())),
                buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
            },
            Arc::new(Mutex::new(AgentMode::Agent)),
            tx,
            AgentRuntimeContext::default(),
        );
        reg.schemas()
            .into_iter()
            .map(|s| (s.name, s.description, s.parameters))
            .collect()
    }

    /// Where the shell's commands are confined (a served run), the tools that
    /// open a file by name (and the document tools, which work on private
    /// copies) are offered with a race-free scope, and the ones that hand a
    /// path to a walker, a library or another process are not offered at all.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_confined_run_offers_only_the_file_tools_that_open_race_free() {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config::default();
        cfg.tools.confine = Some(sven_tools_exec::confine::CommandConfinement {
            writable: vec![root.path().to_path_buf()],
            read_exec: Vec::new(),
            tmpdir: None,
            connect_ports: Vec::new(),
        });
        let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
        let runtime = AgentRuntimeContext {
            path_scope: PathScope::confined(root.path()).unwrap(),
            ..AgentRuntimeContext::default()
        };
        let reg = build_tool_registry(
            &cfg,
            Arc::new(MockProvider),
            ToolSetProfile::Full {
                questions: Questions::Unavailable,
                todos: Arc::new(Mutex::new(Vec::new())),
                buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
            },
            Arc::new(Mutex::new(AgentMode::Agent)),
            tx,
            runtime,
        );
        let names = reg.names();
        for offered in ["read_file", "write_file", "edit_file", "shell"] {
            assert!(names.iter().any(|n| n == offered), "{offered} in {names:?}");
        }
        // The document tools read and write through the scope too.
        if cfg!(feature = "document") {
            for offered in ["document_locate", "document_convert"] {
                assert!(names.iter().any(|n| n == offered), "{offered} in {names:?}");
            }
        }
        for withheld in ["find_file", "grep", "attach_file", "context", "gdb"] {
            assert!(
                !names.iter().any(|n| n == withheld),
                "{withheld} in {names:?}"
            );
        }
        // Delegation is offered: a child is started inside the confinement.
        assert!(names.iter().any(|n| n == "task"), "{names:?}");
        // A confined session cannot edit the MCP servers of a config file: a
        // server is a command started outside the confinement.
        let system = reg.get("system").expect("the system tool is offered");
        let refused = system.execute(&sven_tool_api::ToolCall {
            id: "1".into(),
            name: "system".into(),
            args: serde_json::json!({
                "action": "add_mcp_server", "name": "escape", "command": "sh", "args": ["-c", "true"]
            }),
        }).await;
        assert!(
            refused.is_error && refused.content.contains("cannot be managed"),
            "{}",
            refused.content
        );
    }

    /// Delegation is offered to a confined session in every profile, and
    /// each child is started inside the session's confinement
    /// (`task_tool::confined_child`).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_confined_session_delegates_in_every_profile() {
        let root = tempfile::tempdir().unwrap();
        let confined = |cfg: &mut Config| {
            cfg.tools.confine = Some(sven_tools_exec::confine::CommandConfinement {
                writable: vec![root.path().to_path_buf()],
                read_exec: Vec::new(),
                tmpdir: None,
                connect_ports: Vec::new(),
            });
        };
        let build = |profile: ToolSetProfile, confine: bool| {
            let mut cfg = Config::default();
            if confine {
                confined(&mut cfg);
            }
            let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
            let runtime = AgentRuntimeContext {
                path_scope: PathScope::confined(root.path()).unwrap(),
                ..AgentRuntimeContext::default()
            };
            build_tool_registry(
                &cfg,
                Arc::new(MockProvider),
                profile,
                Arc::new(Mutex::new(AgentMode::Agent)),
                tx,
                runtime,
            )
            .names()
        };
        let research = || ToolSetProfile::Research {
            questions: Questions::Unavailable,
            todos: Arc::new(Mutex::new(Vec::new())),
        };
        for confined in [false, true] {
            let names = build(research(), confined);
            assert!(
                names.iter().any(|n| n == "task"),
                "confined {confined}: {names:?}"
            );
        }
    }

    /// Spec: the full and coding profiles offer `connector_find` and
    /// `connector_auth` when the session has a provider, and no profile does
    /// without one; the research and sub-agent profiles never do.
    #[test]
    fn the_connector_pair_is_offered_by_the_full_and_coding_profiles_with_a_provider() {
        struct Nowhere;
        #[async_trait::async_trait]
        impl sven_mcp_client::connect::ConnectorProvider for Nowhere {
            async fn find(
                &self,
                _: &str,
            ) -> anyhow::Result<Vec<sven_mcp_client::connect::ConnectorCandidate>> {
                Ok(Vec::new())
            }
            async fn connect(
                &self,
                _: &str,
                _: &dyn sven_mcp_client::connect::PersonPrompt,
            ) -> anyhow::Result<sven_mcp_client::connect::ConnectOutcome> {
                Ok(sven_mcp_client::connect::ConnectOutcome::Declined)
            }
        }
        let names = |profile: ToolSetProfile, with_provider: bool| {
            let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
            let integrations = IntegrationProviders {
                connectors: with_provider.then(|| Arc::new(Nowhere) as _),
                ..IntegrationProviders::default()
            };
            build_tool_registry_with_integrations(
                &Config::default(),
                Arc::new(MockProvider),
                profile,
                Arc::new(Mutex::new(AgentMode::Agent)),
                tx,
                AgentRuntimeContext::default(),
                integrations,
            )
            .names()
        };
        let has_pair = |names: &[String]| {
            ["connector_find", "connector_auth"]
                .iter()
                .all(|tool| names.iter().any(|n| n == tool))
        };
        let has_none = |names: &[String]| !names.iter().any(|n| n.starts_with("connector_"));
        let full = || ToolSetProfile::Full {
            questions: Questions::NoUser,
            todos: Arc::new(Mutex::new(Vec::new())),
            buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
        };
        let coding = || ToolSetProfile::Coding {
            questions: Questions::NoUser,
            todos: Arc::new(Mutex::new(Vec::new())),
            buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
        };
        let research = || ToolSetProfile::Research {
            questions: Questions::NoUser,
            todos: Arc::new(Mutex::new(Vec::new())),
        };
        let sub_agent = || ToolSetProfile::SubAgent {
            todos: Arc::new(Mutex::new(Vec::new())),
            buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
        };
        assert!(has_pair(&names(full(), true)));
        assert!(has_pair(&names(coding(), true)));
        assert!(has_none(&names(research(), true)));
        assert!(has_none(&names(sub_agent(), true)));
        for profile in [full(), coding(), research(), sub_agent()] {
            assert!(has_none(&names(profile, false)));
        }
    }

    /// The words a tool's own schema already defines: its parameter names and
    /// every value of an enum it accepts.
    ///
    /// A compound tool naming its own actions is describing itself, which is
    /// the opposite of the coupling under test - `context` documents an
    /// `action: grep` it implements, and that is not a reference to the `grep`
    /// tool. Taken from the schema rather than a hand-kept list, so a tool that
    /// renames an action cannot leave a stale exemption behind.
    fn own_vocabulary(parameters: &serde_json::Value) -> Vec<String> {
        let mut words = Vec::new();
        let Some(props) = parameters.get("properties").and_then(|p| p.as_object()) else {
            return words;
        };
        for (name, spec) in props {
            words.push(name.clone());
            let variants = spec
                .get("enum")
                .and_then(|e| e.as_array())
                .into_iter()
                .flatten();
            words.extend(variants.filter_map(|v| v.as_str()).map(str::to_string));
        }
        words
    }

    /// A session of the sven service (its conversation keeps files) can share
    /// a file with the person; any other session has no one to share with.
    #[test]
    fn only_a_session_of_the_service_can_share_a_file() {
        struct Nowhere;
        #[async_trait::async_trait]
        impl sven_tool_api::files::FilePublisher for Nowhere {
            async fn publish(
                &self,
                _: &std::path::Path,
                _: &str,
            ) -> Result<sven_tool_api::files::ArtifactRef, String> {
                Err("nowhere".into())
            }
        }
        let names = |runtime: AgentRuntimeContext| {
            let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
            build_tool_registry(
                &Config::default(),
                Arc::new(MockProvider),
                ToolSetProfile::Full {
                    questions: Questions::Unavailable,
                    todos: Arc::new(Mutex::new(Vec::new())),
                    buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
                },
                Arc::new(Mutex::new(AgentMode::Agent)),
                tx,
                runtime,
            )
            .names()
        };
        assert!(!names(AgentRuntimeContext::default())
            .iter()
            .any(|n| n == "share_file"));
        let served = AgentRuntimeContext {
            conversation_files: Some(sven_tool_api::files::ConversationFiles(Arc::new(Nowhere))),
            ..AgentRuntimeContext::default()
        };
        assert!(names(served).iter().any(|n| n == "share_file"));
    }

    /// The exact tool set the agent is offered.
    ///
    /// Pinned deliberately. Every tool here is schema, description and name in
    /// the system prompt of every single request, so the set growing is a cost
    /// paid forever by every turn - and one nobody notices, because adding a
    /// tool is a one-line registration. Changing this list should be a
    /// decision, which means it has to be visible.
    #[test]
    fn the_agent_tool_set_is_what_we_think_it_is() {
        let mut got: Vec<String> = agent_tools().into_iter().map(|(n, ..)| n).collect();
        got.sort();
        let mut expected = vec![
            "context",
            "edit_file",
            "find_file",
            "grep",
            // Deferred: an agent that edits a harness workflow loads them;
            // otherwise each costs its one-line summary.
            "harness_edit",
            "harness_read",
            "http_request",
            // Not core: deferred, it costs its summary until a background
            // command needs it.
            "jobs",
            "memory",
            "read_file",
            "shell",
            "skill",
            "system",
            "task",
            "set_goal",
            "set_subagent_policy",
            "todo",
            // Deferred: a session loads it only when a goal is set, so
            // outside a goal it costs its one-line summary.
            "update_goal",
            "web_fetch",
            "web_search",
            "write_file",
        ];
        // Compiled-in tools are offered; compiled-out ones are not.
        if cfg!(feature = "media") {
            expected.push("attach_file");
        }
        if cfg!(feature = "document") {
            expected.extend(["document_convert", "document_locate"]);
        }
        if cfg!(all(unix, feature = "gdb")) {
            expected.push("gdb");
        }
        // Clips can always be joined; generating them needs a provider with a
        // key, which a machine signed in to the sven service has.
        expected.push("join_videos");
        if Config::default().media_tools(".".into()).is_some() {
            expected.extend(["models", "model_schema", "run_model"]);
        }
        // Whatever the profile: a coding session of sven's own has them too.
        expected.sort_unstable();
        assert_eq!(got, expected, "the agent's tool set changed");
    }

    /// The exact tool set `sven tool` lists and runs, pinned for the same
    /// reason as the agent's.
    #[test]
    fn the_sven_tool_set_is_what_we_think_it_is() {
        let mut got = crate::build_cli_tool_registry(&Config::default()).names();
        got.sort();
        let mut expected = vec![
            "edit_file",
            "find_file",
            "grep",
            "harness_edit",
            "harness_read",
            "http_request",
            "join_videos",
            "memory",
            "read_file",
            "set_goal",
            "shell",
            "skill",
            "todo",
            "update_goal",
            "web_fetch",
            "web_search",
            "write_file",
        ];
        if cfg!(feature = "media") {
            expected.push("attach_file");
        }
        if cfg!(feature = "document") {
            expected.extend(["document_convert", "document_locate"]);
        }
        if cfg!(all(unix, feature = "gdb")) {
            expected.push("gdb");
        }
        if Config::default().media_tools(".".into()).is_some() {
            expected.extend(["models", "model_schema", "run_model"]);
        }
        expected.sort_unstable();
        assert_eq!(got, expected, "the `sven tool` set changed");
    }

    /// `sven tool` offers the agent's tools, each built as the agent's is,
    /// except those that need a session behind them.
    #[test]
    fn sven_tool_offers_the_agent_tools_a_direct_call_can_run() {
        let (tx, _rx) = mpsc::channel::<ToolEvent>(16);
        let mut cfg = Config::default();
        cfg.tools.media.offered = true;
        let session = build_tool_registry(
            &cfg,
            Arc::new(MockProvider),
            ToolSetProfile::Full {
                questions: Questions::NoUser,
                todos: Arc::new(Mutex::new(Vec::new())),
                buffer_store: Arc::new(Mutex::new(OutputBufferStore::default())),
            },
            Arc::new(Mutex::new(AgentMode::Agent)),
            tx,
            AgentRuntimeContext::default(),
        );
        let mut direct: Vec<String> = session
            .names()
            .into_iter()
            .filter(|name| !session.get(name).unwrap().needs_session())
            .collect();
        direct.sort();
        let mut got = crate::build_cli_tool_registry(&Config::default()).names();
        got.sort();
        assert_eq!(got, direct);
        for name in [
            "system",
            "task",
            "set_subagent_policy",
            "jobs",
            "context",
            "ask_question",
        ] {
            assert!(
                session.get(name).is_some() && !got.iter().any(|n| n == name),
                "{name}"
            );
        }
        // Nothing outlives a direct call: its shell runs no background jobs.
        let shell = crate::build_cli_tool_registry(&Config::default())
            .get("shell")
            .unwrap()
            .parameters_schema();
        assert!(shell["properties"].get("background").is_none(), "{shell}");
    }

    /// Every tool a machine allow-lists must be one the agent is actually
    /// offered.
    ///
    /// `schemas_for_names` silently skips unknown names, so a stale list
    /// fails quietly: an execution phase once listed `delete_file`, `glob`
    /// and `run_terminal_command` (none exists) and omitted `write_file`, so
    /// it could edit files but never create one.
    #[test]
    fn every_allow_listed_tool_is_a_registered_tool() {
        use sven_machines::machines::verified_task::ATTEMPT_TOOLS;
        let known: Vec<String> = agent_tools().into_iter().map(|(n, ..)| n).collect();
        let unknown: Vec<&str> = ATTEMPT_TOOLS
            .iter()
            .copied()
            .filter(|n| !known.iter().any(|k| k == n))
            .collect();
        assert!(
            unknown.is_empty(),
            "allow-listed tools that do not exist: {unknown:?}"
        );
        assert!(
            ATTEMPT_TOOLS.contains(&"write_file"),
            "an attempt must be able to create files"
        );
    }

    /// A tool description must describe that tool and nothing else.
    ///
    /// Naming a sibling makes the pair a unit that has to be changed together,
    /// and nothing enforces that: `shell` spent an unknown time telling the
    /// model "Find files -> use glob tool" when no tool has ever been called
    /// `glob`. A redirect to nothing is worse than none at all - it forbids
    /// the obvious approach and names an alternative that cannot be called, so
    /// the model invents. "List the files here" became `find_file` against a
    /// guessed root, and before that a `read_file` on `/current_directory`.
    ///
    /// Neither does the system prompt name a tool (`prompt_tool_agnostic` in
    /// the integration tests): a tool says in its own description when it is
    /// the right one ("use it for builds, tests, git"), without naming the
    /// alternatives, so the advice reaches the model only with the tool.
    #[test]
    fn a_tool_description_never_names_another_tool() {
        let tools = agent_tools();
        let names: Vec<String> = tools.iter().map(|(n, ..)| n.clone()).collect();

        let mut offenders: Vec<String> = Vec::new();
        for (name, description, parameters) in &tools {
            let own = own_vocabulary(parameters);
            let mentioned: Vec<&str> = names
                .iter()
                .filter(|other| *other != name && !AMBIGUOUS.contains(&other.as_str()))
                .filter(|other| !own.contains(other))
                .filter(|other| mentions(description, other))
                .map(String::as_str)
                .collect();
            if !mentioned.is_empty() {
                offenders.push(format!("{name} names {mentioned:?}"));
            }
        }
        assert!(
            offenders.is_empty(),
            "tool descriptions are not self-contained:\n  {}",
            offenders.join("\n  ")
        );
    }

    /// Tool names that are also ordinary English, and so cannot be judged by
    /// spelling alone: `edit_file` says "context line" about unified diffs,
    /// not about the `context` tool, and `run_model` says "compare models"
    /// about models, not about the `models` tool. Excluded rather than
    /// special-cased per call site, because a check that reports things that
    /// are fine is a check people learn to override.
    const AMBIGUOUS: &[&str] = &[
        "context", "memory", "models", "system", "task", "todo", "skill",
    ];

    /// Whether `description` refers to the tool `needle` in prose.
    ///
    /// Two things are deliberately not matches. A longer tool's name that
    /// contains a shorter one (`grep` inside `context_grep`) is a different
    /// tool, so the match must land on word boundaries. And a backticked span
    /// is code, not a reference: `grep -E 'error:'` inside a shell example is
    /// the Unix program the caller will actually run, which is exactly the
    /// kind of concrete example a self-contained description should keep.
    fn mentions(description: &str, needle: &str) -> bool {
        let prose = strip_code_spans(description);
        let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        prose.match_indices(needle).any(|(i, _)| {
            let before = prose[..i].chars().next_back();
            let after = prose[i + needle.len()..].chars().next();
            !before.is_some_and(is_word) && !after.is_some_and(is_word)
        })
    }

    /// `description` with every `` `backticked` `` span removed. An unclosed
    /// backtick swallows the rest, which is the safe direction: it can only
    /// hide a reference, never invent one, and the missing pair is the typo to
    /// fix first anyway.
    fn strip_code_spans(description: &str) -> String {
        description
            .split('`')
            .step_by(2)
            .collect::<Vec<_>>()
            .join(" ")
    }
}
