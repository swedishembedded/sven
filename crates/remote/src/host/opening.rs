// SPDX-License-Identifier: Apache-2.0
// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// Swedish Embedded AB implements solutions for running agent sessions on a
// person's own machine for a server for its clients. If your team needs
// expertise in remotely driven agents then you can procure our services by
// sending an email to info@swedishembedded.com.

//! How a hosted session is opened: the model it talks to through the server
//! and the live controller built on the conversation kept so far.

use std::sync::Arc;

use sven_frontend::{SessionController, SessionOptions, SessionSpec};
use sven_model::{CompletionRequest, ModelProvider, ResponseStream};
use sven_model_drivers::ModelConfig;
use sven_turn::trace::{Outcome, Stage};
use sven_vocab::goal::GoalCommand;

use super::conversation_files::ConversationUpload;
use super::hosted::{self, connectors_tool, session_runtime, MOVE_OFFER_TOOLS};
use super::{attachments, SessionActor};
use crate::approvals::{RemoteApprovals, APPROVAL_TIMEOUT};
use sven_tool_api::files::ConversationFiles;

/// Why a turn is refused while the conversation has no model. The
/// conversation itself is not: it opens, runs loops that take no model turn,
/// and continues as soon as a model is chosen.
const NO_MODEL_CHOSEN: &str =
    "no model is chosen for this conversation yet; choose one to continue";

/// The model of a conversation that has none: it stands where one would be,
/// so a loop whose plan takes no model turn needs no model, and a turn that
/// asks for one is refused with [`NO_MODEL_CHOSEN`].
struct NoModelChosen;

#[async_trait::async_trait]
impl ModelProvider for NoModelChosen {
    fn name(&self) -> &str {
        "none"
    }

    fn model_name(&self) -> &str {
        "none"
    }

    async fn complete(&self, _req: CompletionRequest) -> anyhow::Result<ResponseStream> {
        anyhow::bail!(NO_MODEL_CHOSEN)
    }
}

impl SessionActor {
    /// Where this conversation's tools, attachments and files live
    /// ([`super::hosted::conversation_dir`]).
    pub(super) fn conversation_dir(&self) -> anyhow::Result<std::path::PathBuf> {
        super::hosted::conversation_dir(
            &self.context.working_dir,
            self.context.shared_workdir,
            self.id,
        )
    }

    /// The model this conversation talks to, through the server; none until
    /// one is chosen.
    fn chosen_model(&self) -> Option<ModelConfig> {
        #[cfg(test)]
        if let Some(model) = &self.scripted_model {
            return Some(model.clone());
        }
        let name = self.model.clone()?;
        Some(ModelConfig {
            provider: "openai".into(),
            name,
            base_url: Some(self.context.openai_base_url.clone()),
            api_key: Some(self.context.token.clone()),
            // Each call names this conversation, so the server records what
            // it cost under it.
            session: Some(self.id.to_string()),
            ..ModelConfig::default()
        })
    }

    /// The model this conversation talks to, or the refusal of a turn that
    /// needs one before one is chosen.
    pub(super) fn model_config(&self) -> anyhow::Result<ModelConfig> {
        self.chosen_model()
            .ok_or_else(|| anyhow::anyhow!(NO_MODEL_CHOSEN))
    }

    /// The provider a loop run of this conversation asks its model turns of:
    /// the chosen model's, or [`NoModelChosen`] when there is none.
    pub(super) fn run_model_provider(&self) -> anyhow::Result<Arc<dyn ModelProvider>> {
        match self.chosen_model() {
            Some(model) => sven_bootstrap::model_provider::unprobed(&model),
            None => Ok(Arc::new(NoModelChosen)),
        }
    }

    /// Opens the live session on the conversation kept so far.
    pub(super) async fn open_controller(
        &mut self,
        model: ModelConfig,
    ) -> anyhow::Result<SessionController> {
        let preparing = self.trace.open(Stage::WorkspacePrepare);
        let dir = self.conversation_dir()?;
        // The host's configuration, with what its environment lends now.
        let config = self.context.environment.merged(&self.context.config);
        let mut runtime = session_runtime(
            &config,
            &dir,
            self.context.hosted,
            self.context.shared_workdir,
        )?;
        hosted::tell_reply_language(&mut runtime, self.reply_language.as_deref());
        // On a person's computer or in their environment, the agent's own
        // place for temporary files. A hosted host's sandbox has its own.
        if !self.context.hosted {
            runtime.scratch_dir = sven_roots::cache_dir().and_then(|cache| {
                super::hosted::scratch_dir(&cache, self.id)
                    .map_err(|e| tracing::warn!("session {}: no scratch directory: {e:#}", self.id))
                    .ok()
            });
        }
        // What its tools write, such as a converted document, can become a
        // file of this conversation, and of no other.
        runtime.conversation_files = Some(ConversationFiles(Arc::new(ConversationUpload {
            client: self.context.client.clone(),
            conversation: self.id,
            working_dir: dir.clone(),
            reach: self.context.share_reach.clone(),
        })));
        // The OCR model the person prefers, as the server says it with each
        // input, reads what no request names a model for.
        runtime.preferred_ocr_model = Some(self.ocr_model.clone());
        // The tools of the apps the person names are offered in full.
        runtime.mentioned_tools = Some(self.mentioned.clone());
        runtime.trace = self.trace.clone();
        let skills = runtime.skills.clone();
        self.skills = Some(Arc::new(move || {
            skills
                .get()
                .iter()
                .filter(|s| s.origin == sven_workspace::SkillOrigin::Served)
                .map(|s| (s.command.clone(), s.description.clone()))
                .collect()
        }));
        // Its background commands are this session's, whatever controller
        // runs it.
        runtime.background_jobs = Some(Arc::clone(&self.jobs));
        // Its sub-agents take the host's slots, shared by every session here.
        runtime.subagent_slots = Some(Arc::clone(&self.context.subagent_slots));
        runtime.loop_block = Some(self.loops.block.clone());
        // Its documents keep to the host's budget, shared likewise.
        runtime.document_budget = Some(Arc::clone(&self.context.document_budget));
        // Its memory store is the host's, opened once for all of them.
        runtime.memory_stores = self.context.memory_stores.clone();
        // Its skills from the server are the host's, read once for all of them.
        runtime
            .served_skills
            .clone_from(&self.context.served_skills);
        let mut options = SessionOptions::new(
            attachments::for_session(&config, self.id, &dir),
            runtime,
            self.events_tx.clone(),
        );
        // The loop its agent makes and starts is the conversation's loop.
        options.conversation_loop = Some(Arc::new(super::loop_port::ConversationLoops {
            session_id: self.id,
            calls: self.loops.calls.clone(),
            desk: Arc::clone(&self.loops.desk),
            revisions: Arc::clone(&self.loops.revisions),
            activity: Arc::clone(&self.activity),
        }));
        options.journal = self.journal().await;
        // Reports go to the server only when the person lets them
        // (`automatic`); the server's own setting still decides each one.
        if config.diagnostics.mode == sven_diagnostics::DiagnosticsMode::Automatic {
            options.diagnostics_submitter = Some(Arc::new(
                crate::client::ConversationReports::new(self.context.client.clone(), self.id),
            ));
        }
        // A tool that asks first asks the person at the server.
        options.permission_requester = Some(Arc::new(RemoteApprovals {
            session_id: self.id,
            pending: self.approvals.clone(),
            ask: self.context.asks.clone(),
            timeout: APPROVAL_TIMEOUT,
            turn: self.turn.clone(),
            run: None,
            approved: Arc::default(),
        }));
        // The first answer can already use the servers' tools, and a server
        // that lists them later (or changes them) still reaches the session:
        // nothing here shows MCP events, so nothing else would pick them up.
        options.wait_for_mcp_tools_ms = Some(self.context.mcp_tools_wait_ms);
        // The agent's questions go to whoever has the conversation open.
        let (asks, asked) = tokio::sync::mpsc::channel(4);
        options.gates = sven_frontend::Gates::Modal(asks);
        self.context.questions.serve(
            self.id,
            asked,
            self.context.uploads.clone(),
            super::questions::ANSWER_WITHIN,
        );
        let spec = SessionSpec::for_mode(sven_vocab::AgentMode::Agent, model);
        let history = std::mem::take(&mut self.history);
        preparing.finish(Outcome::Ok);
        let (controller, _notices) = SessionController::open(options, spec, history).await?;
        controller.follow_mcp_tools();
        if self.context.hosted {
            pin_move_offer_tools(&controller, &self.context.config.tools.preload);
        }
        // A goal kept from before the session was let go (a restart, a
        // replaced conversation) comes back; an active one comes back paused.
        if let Some(goal) = self.goal.clone() {
            let restore = GoalCommand::Restore {
                goal: Box::new(goal),
            };
            if let Err(e) = controller.goal(restore, false).await {
                tracing::debug!("session {}: its goal is not restored: {e}", self.id);
            }
        }
        Ok(controller)
    }
}

/// Has a hosted `controller`'s session start with the configured `preload`
/// and the move offer's tools loaded, when the server serves them: the same
/// condition that puts the offer in the prompt (`hosted::session_runtime`), so
/// the two agree. They are among hundreds of connector tools a deferred
/// session lists by category only, so they are offered in full from the first
/// request instead of left for the model to find.
fn pin_move_offer_tools(controller: &SessionController, preload: &[String]) {
    let registry = controller.tool_registry();
    if registry
        .get(&connectors_tool(MOVE_OFFER_TOOLS[1]))
        .is_none()
    {
        return;
    }
    let mut names = preload.to_vec();
    names.extend(MOVE_OFFER_TOOLS.iter().map(|tool| connectors_tool(tool)));
    registry.set_preload(&names);
}
