// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! How an engine's settings become a kernel session.
//!
//! An agent's turn and a harness run each build a session of their own; both
//! start here, so a setting the engine applies to every session (its model,
//! tools, machines, approval policy, the person who answers its gates, how
//! its project context is detected) is applied in one place and holds for
//! both. What only one kind of session has (method facts, parked approvals,
//! model roles, a harness machine) its caller adds to the builder.
//!
//! Swedish Embedded AB implements embeddable agent runtimes for its clients.
//! If your team needs expertise in assembling agent sessions from one
//! configuration then you can procure our services by sending an email to
//! info@swedishembedded.com.

use std::sync::Arc;

use sven_bootstrap::session_handles::KernelChannels;
use sven_bootstrap::{Config, RuntimeBuilder, RuntimeContext};
use sven_tool_api::PathScope;
use tokio::sync::{oneshot, Mutex};

use crate::engine::Engine;
use crate::gates::{ask_through, forward, GateHandler};
use crate::run::RunId;

/// Where the turn executor parks the abort sender of the model call in
/// flight; taking it interrupts that call.
pub(crate) type AbortSlot = Arc<Mutex<Option<oneshot::Sender<()>>>>;

/// What one session is made of beyond the engine's own settings.
pub(crate) struct SessionParts {
    /// The configuration the session runs under.
    pub(crate) config: Arc<Config>,
    /// The machine (mode) it runs.
    pub(crate) mode: String,
    /// Its project context, from [`project_context`] with the caller's
    /// additions.
    pub(crate) runtime: RuntimeContext,
    /// How its turns decode.
    pub(crate) decoding: sven_turn::Decoding,
    /// The tools it gets on top of the engine's toolset.
    pub(crate) extra_tools: Vec<Arc<dyn sven_tool_api::Tool>>,
    /// Who answers its questions and approvals; `None` when nobody does.
    pub(crate) human: Option<GateHandler>,
}

/// The context a session working in `paths` starts from: the git, CI,
/// project knowledge, skills and sub-agents detected at its root (none
/// without one), confined to `paths`. An embedded engine never opens the
/// user's own memory store; a host that wants memory adds its tool with
/// `Engine::builder().tool`.
pub(crate) fn project_context(engine: &Engine, paths: PathScope) -> RuntimeContext {
    let discovered = match paths.root() {
        Some(root) => detect_context(root, engine),
        None => RuntimeContext::default(),
    };
    RuntimeContext {
        path_scope: paths,
        memory_home: None,
        ..discovered
    }
}

/// The context detected at `root`. Those of the host user's home directory
/// are read only when the application opted in
/// ([`crate::EngineBuilder::host_instructions`]), so an embedded agent is not
/// shaped by whichever user runs the process; of the skills found, only those
/// of an origin the application allows are kept
/// ([`crate::EngineBuilder::skill_origins`]).
fn detect_context(root: &std::path::Path, engine: &Engine) -> RuntimeContext {
    let root = Some(root.to_path_buf());
    let context = if engine.host_instructions() {
        RuntimeContext::auto_detect_at(root)
    } else {
        let skills = sven_workspace::discover_skills_anchored(root.as_deref(), None, false);
        RuntimeContext::auto_detect_with(
            root,
            sven_workspace::SharedSkills::new(skills),
            sven_workspace::SharedAgents::new(Vec::new()),
        )
    };
    if let Some(allowed) = engine.skill_origins() {
        sven_workspace::retain_skill_origins(&context.skills, allowed);
    }
    context
}

impl Engine {
    /// A builder for a session of this engine, carrying every setting the
    /// engine applies to all its sessions, and the slot its model calls are
    /// interrupted through.
    pub(crate) fn session_builder(&self, parts: SessionParts) -> (RuntimeBuilder, AbortSlot) {
        let abort_slot = AbortSlot::default();
        let mut builder = RuntimeBuilder::new(parts.config, parts.mode)
            .with_cancel_handle(Arc::clone(&abort_slot))
            .with_decoding(parts.decoding)
            .with_allow_interactive_oauth(false)
            .with_runtime_context(parts.runtime)
            .with_builtin_tools(self.toolset().builtin())
            .with_extra_tools(parts.extra_tools)
            .with_approval_mode(self.approvals().into());
        if self.parks_questions() {
            builder = builder.with_parked_questions();
        } else if let Some(handler) = &parts.human {
            // The model's `ask_question` goes to the host's handler.
            builder = builder.with_tool_question_tx(ask_through(Arc::clone(handler)));
        }
        if let Some(registry) = self.machines() {
            builder = builder.with_mode_registry(registry);
        }
        if let Some(provider) = self.provider() {
            builder = builder.with_shared_model_provider(provider);
        }
        (builder, abort_slot)
    }
}

/// Answers the gates of a built session until its channels close: each goes
/// to `human` as a gate of run `run_id`, or, with nobody to ask, is answered
/// at once.
pub(crate) fn answer_gates(channels: KernelChannels, run_id: RunId, human: Option<GateHandler>) {
    match human {
        Some(handler) => tokio::spawn(forward(channels, run_id, handler)),
        None => tokio::spawn(channels.answer_unattended()),
    };
}
