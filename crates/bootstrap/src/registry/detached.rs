// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The tools of a profile with no session behind them, for re-running the
//! calls a recorded session made.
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

use super::build_tool_registry;
use crate::context::ToolSetProfile;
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
