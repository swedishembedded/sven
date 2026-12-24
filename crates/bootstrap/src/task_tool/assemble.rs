// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements agents whose delegation the person controls
// for its clients. If your team needs expertise in bounding what AI agents
// spend on sub-agents then you can procure our services by sending an email to
// info@swedishembedded.com.

//! Building a [`TaskTool`]: the blank tool and what a session holds it to,
//! and the one way a session assembles it from its configuration
//! ([`TaskTool::for_session`]), so every profile that offers `task` holds its
//! children to the same terms.

use super::*;
use crate::context::SUBAGENT_DEPTH_ENV;

/// What a session gives the `task` tool beyond its configuration.
pub(crate) struct SessionTaskParts {
    pub buffer_store: Arc<Mutex<OutputBufferStore>>,
    pub tool_event_tx: mpsc::Sender<ToolEvent>,
    pub model: String,
    pub agents: SharedAgents,
    pub parent_mode: Arc<Mutex<AgentMode>>,
    pub scope: PathScope,
    pub chunks: Option<Arc<sven_executors::ChunkSession>>,
    pub near_match: Option<Arc<dyn NearMatch>>,
    pub approver: Option<ChildApprover>,
    pub approval_mode: ApprovalMode,
    pub subagents: Arc<SessionSubagents>,
    /// The host's sub-agent slots, when it keeps a limit across sessions.
    pub host_slots: Option<Arc<sven_tool_api::subagent_slots::SubagentSlots>>,
    pub trace: sven_turn::trace::TurnTrace,
}

impl TaskTool {
    /// The `task` tool of a session configured by `cfg`.
    #[must_use]
    pub(crate) fn for_session(cfg: &crate::config::Config, parts: SessionTaskParts) -> Self {
        Self::new(
            parts.buffer_store,
            parts.tool_event_tx,
            Some(parts.model),
            parts.agents,
            parts.parent_mode,
        )
        .with_scope(parts.scope)
        .with_chunks(parts.chunks)
        .with_near_match(parts.near_match)
        .with_delegation(cfg.delegation)
        .with_wall_clock(cfg.agent.child_run_timeout())
        .with_turn_budgets(Some(cfg.agent.max_tool_rounds), cfg.model.max_output_tokens)
        .with_approver(parts.approver, parts.approval_mode)
        .with_disabled_tools(cfg.tools.disabled.clone())
        .with_command_patterns(&cfg.tools)
        .with_media(cfg.media_endpoint())
        .with_parent_terms(ParentTerms::of(cfg))
        .with_confinement(cfg.tools.confine.clone())
        .with_executable(cfg.agent.child_executable.clone())
        .with_subagents(parts.subagents)
        .with_host_slots(parts.host_slots)
        .with_trace(parts.trace)
    }
}

impl TaskTool {
    pub fn new(
        buffer_store: Arc<Mutex<OutputBufferStore>>,
        tool_event_tx: mpsc::Sender<ToolEvent>,
        default_model: Option<String>,
        agents: SharedAgents,
        parent_mode: Arc<Mutex<AgentMode>>,
    ) -> Self {
        Self {
            buffer_store,
            tool_event_tx,
            default_model,
            agents,
            parent_mode,
            scope: PathScope::default(),
            wall_clock: None,
            max_tool_rounds: None,
            max_output_tokens: None,
            approver: None,
            approval_mode: ApprovalMode::Auto,
            disabled_tools: Vec::new(),
            command_patterns: None,
            media: None,
            terms: None,
            confinement: None,
            executable: None,
            runner: Arc::new(AcpProcessRunner),
            worktree_root: isolation::default_worktree_root(),
            chunks: None,
            ledger: Arc::default(),
            subgoals: Arc::default(),
            near_match: None,
            delegation: crate::config::DelegationConfig::default(),
            is_subagent: std::env::var(SUBAGENT_DEPTH_ENV).is_ok(),
            subagents: Arc::default(),
            host_slots: None,
            trace: sven_turn::trace::TurnTrace::default(),
        }
    }

    /// Runs each sub-agent as a stage of `trace`'s turn and hands it a child
    /// of the turn's trace context in its prompt's `_meta`.
    #[must_use]
    pub fn with_trace(mut self, trace: sven_turn::trace::TurnTrace) -> Self {
        self.trace = trace;
        self
    }

    /// Holds every sub-agent to the host's slots too, shared by all its
    /// sessions.
    #[must_use]
    pub fn with_host_slots(
        mut self,
        slots: Option<Arc<sven_tool_api::subagent_slots::SubagentSlots>>,
    ) -> Self {
        self.host_slots = slots;
        self
    }

    /// Holds every sub-agent to the session's `subagents` policy.
    #[must_use]
    pub fn with_subagents(mut self, subagents: Arc<SessionSubagents>) -> Self {
        self.subagents = subagents;
        self
    }

    /// Lets `advisor` say whether two near-identical read-only goals are one.
    #[must_use]
    pub(crate) fn with_near_match(mut self, advisor: Option<Arc<dyn NearMatch>>) -> Self {
        self.near_match = advisor;
        self
    }

    /// Holds each call to `delegation.policy` and its numbers.
    #[must_use]
    pub fn with_delegation(mut self, delegation: crate::config::DelegationConfig) -> Self {
        self.delegation = delegation;
        self
    }

    /// Lets a call brief its sub-agent from the chunks of `session`'s store.
    #[must_use]
    pub fn with_chunks(mut self, session: Option<Arc<sven_executors::ChunkSession>>) -> Self {
        self.chunks = session;
        self
    }

    /// Holds each child to these turn budgets - the session's own.
    #[must_use]
    pub fn with_turn_budgets(
        mut self,
        max_tool_rounds: Option<u32>,
        max_output_tokens: Option<u32>,
    ) -> Self {
        self.max_tool_rounds = max_tool_rounds;
        self.max_output_tokens = max_output_tokens;
        self
    }

    /// Stops each child after `budget` of wall-clock time, if bounded.
    #[must_use]
    pub fn with_wall_clock(mut self, budget: Option<Duration>) -> Self {
        self.wall_clock = budget;
        self
    }

    /// Holds each child to the session's `approval_mode`, and puts the child
    /// permission requests the contract does not allow outright to
    /// `approver` instead of refusing them.
    #[must_use]
    pub fn with_approver(
        mut self,
        approver: Option<ChildApprover>,
        approval_mode: ApprovalMode,
    ) -> Self {
        self.approver = approver;
        self.approval_mode = approval_mode;
        self
    }

    /// Keeps each child from running `tools`, as the session does not run
    /// them (`tools.disabled`).
    #[must_use]
    pub fn with_disabled_tools(mut self, tools: Vec<String>) -> Self {
        self.disabled_tools = tools;
        self
    }

    /// Hands children files through the session's model service, and has
    /// what they make belong to the same conversation.
    #[must_use]
    pub fn with_media(
        mut self,
        media: Option<(
            sven_tools_media::MediaEndpoint,
            sven_tools_media::MediaConfig,
        )>,
    ) -> Self {
        self.media = media;
        self
    }

    /// Holds each child to `terms` (its parent's allow list and endpoints).
    #[must_use]
    pub fn with_parent_terms(mut self, terms: Option<ParentTerms>) -> Self {
        self.terms = terms;
        self
    }

    /// Starts each child process inside `confinement`, the confinement of the
    /// parent's own commands: the child and everything it starts reach no more
    /// than they do, and cannot loosen it.
    #[must_use]
    pub fn with_confinement(
        mut self,
        confinement: Option<sven_tools_exec::confine::CommandConfinement>,
    ) -> Self {
        self.confinement = confinement;
        self
    }

    /// Runs children with the `sven` executable at `path`, for an embedding
    /// application whose own executable is not `sven`.
    #[must_use]
    pub fn with_executable(mut self, path: Option<PathBuf>) -> Self {
        self.executable = path;
        self
    }

    /// Holds each child to the session's shell-command patterns.
    #[must_use]
    pub fn with_command_patterns(mut self, tools: &crate::config::ToolsConfig) -> Self {
        let patterns = (
            tools.deny_patterns.clone(),
            tools.auto_approve_patterns.clone(),
        );
        self.command_patterns = Some(patterns);
        self
    }

    /// Makes isolated children's worktrees under `root`.
    #[cfg(test)]
    pub(super) fn with_worktree_root(mut self, root: PathBuf) -> Self {
        self.worktree_root = root;
        self
    }

    /// Runs children with `runner` instead of a `sven acp serve` process.
    #[cfg(test)]
    pub(super) fn with_runner(mut self, runner: Arc<dyn ChildRunner>) -> Self {
        self.runner = runner;
        self
    }

    /// Holds children inside `scope`'s root rather than the process working
    /// directory.
    #[must_use]
    pub fn with_scope(mut self, scope: PathScope) -> Self {
        self.scope = scope;
        self
    }
}
