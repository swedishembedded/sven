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
use super::{attachments, SessionActor, SkillList};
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
    pub(super) fn chosen_model(&self) -> Option<ModelConfig> {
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

    /// Gathers what opening this conversation's live session takes, from the
    /// actor: cheap, and apart from the journal's handshake it waits for
    /// nothing. The opening itself ([`OpeningJob::run`]) runs on a worker
    /// task, so the actor's message loop stays free while it does.
    ///
    /// # Errors
    ///
    /// The conversation's directory cannot be made.
    pub(super) async fn prepare_opening(
        &mut self,
        model: ModelConfig,
    ) -> anyhow::Result<OpeningJob> {
        let dir = self.conversation_dir()?;
        let journal = self.journal().await;
        // The agent's questions go to whoever has the conversation open.
        let (asks, asked) = tokio::sync::mpsc::channel(4);
        Ok(OpeningJob {
            id: self.id,
            context: Arc::clone(&self.context),
            dir,
            model,
            reply_language: self.reply_language.clone(),
            ocr_model: self.ocr_model.clone(),
            mentioned: self.mentioned.clone(),
            trace: self.trace.clone(),
            jobs: Arc::clone(&self.jobs),
            loop_block: self.loops.block.clone(),
            // The loop its agent makes and starts is the conversation's loop.
            conversation_loop: Arc::new(super::loop_port::ConversationLoops {
                session_id: self.id,
                calls: self.loops.calls.clone(),
                desk: Arc::clone(&self.loops.desk),
                revisions: Arc::clone(&self.loops.revisions),
                activity: Arc::clone(&self.activity),
            }),
            journal,
            // A tool that asks first asks the person at the server.
            permission_requester: Arc::new(RemoteApprovals {
                session_id: self.id,
                pending: self.approvals.clone(),
                ask: self.context.asks.clone(),
                timeout: APPROVAL_TIMEOUT,
                turn: self.turn.clone(),
                run: None,
                approved: Arc::default(),
            }),
            events: self.events_tx.clone(),
            asks,
            asked,
            history: self.history.clone(),
            goal: self.goal.clone(),
        })
    }

    /// Takes the live session an opening made as this conversation's: its
    /// skills are known from here, and the conversation kept so far is now
    /// the session's own.
    pub(super) fn adopt(&mut self, opened: Opened) -> SessionController {
        self.skills = Some(opened.skills);
        self.history.clear();
        opened.controller
    }

    /// Opens the live session on the conversation kept so far, without
    /// installing it.
    #[cfg(test)]
    pub(super) async fn open_controller(
        &mut self,
        model: ModelConfig,
    ) -> anyhow::Result<SessionController> {
        let opened = self.prepare_opening(model).await?.run().await?;
        Ok(self.adopt(opened))
    }
}

/// A live session an opening made, and what the actor keeps beside it.
pub(super) struct Opened {
    pub(super) controller: SessionController,
    /// The served skills as (command, description).
    skills: SkillList,
}

/// Everything opening a conversation's live session takes, owned, so it runs
/// on a worker task apart from the actor. The actor's state it was taken
/// from is not read again: whatever changes the conversation while it runs
/// (a replaced history, a clear) drops the opening
/// ([`super::early_opening`]).
pub(super) struct OpeningJob {
    id: uuid::Uuid,
    context: Arc<super::SessionContext>,
    dir: std::path::PathBuf,
    model: ModelConfig,
    reply_language: Option<String>,
    ocr_model: sven_tool_api::preference::PreferredModel,
    mentioned: sven_tool_api::mentions::MentionedTools,
    trace: sven_turn::trace::TurnTrace,
    jobs: Arc<sven_tool_api::jobs::JobTable>,
    loop_block: sven_turn::SharedLoopBlock,
    conversation_loop: Arc<dyn sven_bootstrap::loop_tool::ConversationLoop>,
    journal: Option<sven_journal::Journal>,
    permission_requester: Arc<dyn sven_tool_api::PermissionRequester>,
    events: tokio::sync::mpsc::Sender<sven_machines::AgentEvent>,
    asks: tokio::sync::mpsc::Sender<sven_tools_agent::QuestionRequest>,
    asked: tokio::sync::mpsc::Receiver<sven_tools_agent::QuestionRequest>,
    history: Vec<sven_model::Message>,
    goal: Option<sven_vocab::goal::Goal>,
}

impl OpeningJob {
    /// Builds the session: the runtime (its scans of the project run where
    /// they block no task of the runtime), the controller, and the wait for
    /// the tool servers' answers, so the first turn has their tools.
    ///
    /// # Errors
    ///
    /// The runtime cannot be built, or the session cannot be opened.
    pub(super) async fn run(self) -> anyhow::Result<Opened> {
        let Self {
            id,
            context,
            dir,
            model,
            reply_language,
            ocr_model,
            mentioned,
            trace,
            jobs,
            loop_block,
            conversation_loop,
            journal,
            permission_requester,
            events,
            asks,
            asked,
            history,
            goal,
        } = self;
        let preparing = trace.open(Stage::WorkspacePrepare);
        // The host's configuration, with what its environment lends now.
        let config = context.environment.merged(&context.config);
        let mut runtime = {
            let (config, dir) = (Arc::clone(&config), dir.clone());
            let (hosted, shared) = (context.hosted, context.shared_workdir);
            tokio::task::spawn_blocking(move || session_runtime(&config, &dir, hosted, shared))
                .await
                .map_err(|e| anyhow::anyhow!("the project scan stopped: {e}"))??
        };
        hosted::tell_reply_language(&mut runtime, reply_language.as_deref());
        // On a person's computer or in their environment, the agent's own
        // place for temporary files. A hosted host's sandbox has its own.
        if !context.hosted {
            runtime.scratch_dir = sven_roots::cache_dir().and_then(|cache| {
                super::hosted::scratch_dir(&cache, id)
                    .map_err(|e| tracing::warn!("session {id}: no scratch directory: {e:#}"))
                    .ok()
            });
        }
        // What its tools write, such as a converted document, can become a
        // file of this conversation, and of no other.
        runtime.conversation_files = Some(ConversationFiles(Arc::new(ConversationUpload {
            client: context.client.clone(),
            conversation: id,
            working_dir: dir.clone(),
            reach: context.share_reach.clone(),
        })));
        // The OCR model the person prefers, as the server says it with each
        // input, reads what no request names a model for.
        runtime.preferred_ocr_model = Some(ocr_model);
        // The tools of the apps the person names are offered in full.
        runtime.mentioned_tools = Some(mentioned);
        runtime.trace = trace.clone();
        let skills = runtime.skills.clone();
        let skills: SkillList = Arc::new(move || {
            skills
                .get()
                .iter()
                .filter(|s| s.origin == sven_workspace::SkillOrigin::Served)
                .map(|s| (s.command.clone(), s.description.clone()))
                .collect()
        });
        // Its background commands are this session's, whatever controller
        // runs it.
        runtime.background_jobs = Some(jobs);
        // Its sub-agents take the host's slots, shared by every session here.
        runtime.subagent_slots = Some(Arc::clone(&context.subagent_slots));
        runtime.loop_block = Some(loop_block);
        // Its documents keep to the host's budget, shared likewise.
        runtime.document_budget = Some(Arc::clone(&context.document_budget));
        // Its memory store is the host's, opened once for all of them.
        runtime.memory_stores = context.memory_stores.clone();
        // Its skills from the server are the host's, read once for all of them.
        runtime.served_skills.clone_from(&context.served_skills);
        let mut options =
            SessionOptions::new(attachments::for_session(&config, id, &dir), runtime, events);
        options.conversation_loop = Some(conversation_loop);
        options.journal = journal;
        // Reports go to the server only when the person lets them
        // (`automatic`); the server's own setting still decides each one.
        if config.diagnostics.mode == sven_diagnostics::DiagnosticsMode::Automatic {
            options.diagnostics_submitter = Some(Arc::new(
                crate::client::ConversationReports::new(context.client.clone(), id),
            ));
        }
        options.permission_requester = Some(permission_requester);
        // The first answer can already use the servers' tools, and a server
        // that lists them later (or changes them) still reaches the session:
        // nothing here shows MCP events, so nothing else would pick them up.
        options.wait_for_mcp_tools_ms = Some(context.mcp_tools_wait_ms);
        options.gates = sven_frontend::Gates::Modal(asks);
        context.questions.serve(
            id,
            asked,
            context.uploads.clone(),
            super::questions::ANSWER_WITHIN,
        );
        let spec = SessionSpec::for_mode(sven_vocab::AgentMode::Agent, model);
        preparing.finish(Outcome::Ok);
        let (controller, _notices) = SessionController::open(options, spec, history).await?;
        controller.follow_mcp_tools();
        if context.hosted {
            pin_move_offer_tools(&controller, &context.config.tools.preload).await;
        }
        // A goal kept from before the session was let go (a restart, a
        // replaced conversation) comes back; an active one comes back paused.
        if let Some(goal) = goal {
            let restore = GoalCommand::Restore {
                goal: Box::new(goal),
            };
            if let Err(e) = controller.goal(restore, false).await {
                tracing::debug!("session {id}: its goal is not restored: {e}");
            }
        }
        Ok(Opened { controller, skills })
    }
}

/// Has a hosted `controller`'s session start with the configured `preload`
/// and the move offer's tools loaded, when the server serves them: the same
/// condition that puts the offer in the prompt (`hosted::session_runtime`), so
/// the two agree. They are among hundreds of connector tools a deferred
/// session lists by category only, so they are offered in full from the first
/// request instead of left for the model to find.
///
/// A session that did not wait for its tool servers has no such tool yet:
/// the pin is made when the servers settled, if they serve it then. The
/// prompt is fixed at the build and so says nothing of the offer in that
/// case; until the pin the tools are found by discovery.
async fn pin_move_offer_tools(controller: &SessionController, preload: &[String]) {
    let registry = controller.tool_registry();
    let preload = preload.to_vec();
    let mut pinning = Box::pin(async move {
        let suggest = connectors_tool(MOVE_OFFER_TOOLS[1]);
        // Returns at once when the tool is registered. A required server
        // that failed is reported to the call that needs it; here the
        // tools are then simply not there.
        let _ = registry.settle_for(&suggest).await;
        if registry.get(&suggest).is_none() {
            return;
        }
        let mut names = preload;
        names.extend(MOVE_OFFER_TOOLS.iter().map(|tool| connectors_tool(tool)));
        registry.set_preload(&names);
    });
    if futures::poll!(pinning.as_mut()).is_pending() {
        tokio::spawn(pinning);
    }
}
