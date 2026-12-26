// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Tool registries with no session behind them: for re-running the calls a
//! recorded session made, and for `sven tool`'s direct calls.
//!
//! Swedish Embedded AB implements reproducible agent runs for its clients. If
//! your team needs expertise in replaying what an agent did then you can
//! procure our services by sending an email to info@swedishembedded.com.

use std::sync::Arc;

use sven_model::ModelProvider;
use sven_tool_registry::{NamePolicy, ToolRegistry};
use sven_turn::AgentRuntimeContext;
use sven_vocab::AgentMode;
use tokio::sync::{mpsc, Mutex};

use super::{build_profile_full, build_tool_registry, FullProfileParams};
use crate::context::{Questions, ToolSetProfile};
use crate::Config;

/// How many tool events a detached registry's tools may queue; nobody reads
/// them.
const UNREAD_EVENTS: usize = 64;

/// A registry of `profile`'s tools (none without one) and `extra_tools` over
/// them, outside any session: a fork's replay and `--rerun-toolcalls` run a
/// recording's calls on it.
///
/// It holds what a session of `cfg` would: `extra_tools` win a name
/// collision, and `tools.disabled` and `tools.only` hold, so a call the
/// session could not have run is not run here either. What its tools share
/// with a session (the mode, which is `agent`, and the tool events) is its
/// own and goes nowhere.
pub fn detached_tool_registry(
    cfg: &Config,
    model: Arc<dyn ModelProvider>,
    profile: Option<ToolSetProfile>,
    runtime: AgentRuntimeContext,
    extra_tools: Vec<Arc<dyn sven_tool_api::Tool>>,
) -> ToolRegistry {
    let mut registry = match profile {
        Some(profile) => {
            let (events, _unread) = mpsc::channel(UNREAD_EVENTS);
            build_tool_registry(
                cfg,
                model,
                profile,
                Arc::new(Mutex::new(AgentMode::Agent)),
                events,
                runtime,
            )
        }
        None => ToolRegistry::new(),
    };
    for tool in extra_tools {
        registry.register_arc(tool);
    }
    registry.set_name_policy(NamePolicy::new(
        &cfg.tools.disabled,
        cfg.tools.only.as_deref(),
    ));
    registry
}

/// The tools `sven tool` lists and runs: a session's, as sven's own agent
/// session of `cfg` is offered them, without the ones that need a session
/// ([`sven_tool_api::Tool::needs_session`]). There is no live model:
/// `attach_file` assumes nothing of one, and the shell runs no background
/// jobs, since nothing outlives the call.
pub fn build_cli_tool_registry(cfg: &Config) -> ToolRegistry {
    let mut cfg = cfg.clone();
    // sven's own sessions run other models with this machine's sign-in.
    cfg.tools.media.offered = true;
    let (events, _unread) = mpsc::channel(UNREAD_EVENTS);
    let mut registry = build_profile_full(FullProfileParams {
        cfg: &cfg,
        model: None,
        mode_lock: Arc::new(Mutex::new(AgentMode::Agent)),
        questions: Questions::Unavailable,
        todos: Arc::default(),
        tool_event_tx: events,
        runtime: &AgentRuntimeContext::default(),
        buffer_store: Arc::default(),
        include_gdb_context: true,
        approver: None,
        approval_mode: sven_vocab::ApprovalMode::default(),
        expansion: None,
        journal: None,
        chunks: None,
        near_match: None,
        connectors: None,
    });
    for name in registry.names() {
        if registry.get(&name).is_some_and(|tool| tool.needs_session()) {
            registry.remove(&name);
        }
    }
    registry
}
