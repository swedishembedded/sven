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
use sven_model_drivers::ModelConfig;
use sven_vocab::goal::GoalCommand;

use super::conversation_files::ConversationUpload;
use super::hosted::{connectors_tool, session_runtime, MOVE_OFFER_TOOLS};
use super::{attachments, SessionActor};
use crate::approvals::{RemoteApprovals, APPROVAL_TIMEOUT};
use sven_tool_api::files::ConversationFiles;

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

    /// The model this conversation talks to, through the server.
    pub(super) fn model_config(&self) -> anyhow::Result<ModelConfig> {
        #[cfg(test)]
        if let Some(model) = &self.scripted_model {
            return Ok(model.clone());
        }
        let name = self
            .model
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no model was chosen for this conversation"))?;
        Ok(ModelConfig {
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

    /// The conversation's journal, opened on first use under the host's
    /// session store and written as this host run. A journal that cannot be
    /// opened (another process writes it) is reported, and the session runs
    /// without one.
    fn journal(&mut self) -> Option<sven_journal::Journal> {
        if self.journal.is_none() {
            let writer = sven_journal::Writer::host(
                self.context
                    .client
                    .attached()
                    .map_or_else(|| "unattached".to_string(), |(_, run)| run.to_string()),
            );
            let root = self.context.sessions.journal_root();
            self.journal = sven_journal::Journal::open(&root, &self.id.to_string(), writer)
                .map_err(|e| tracing::warn!("session {}: no journal: {e}", self.id))
                .ok();
        }
        self.journal.clone()
    }

    /// Records in the journal what the host did with the server's command
    /// being handled (the input answered as `self.asking`): accepted, or
    /// refused for `refused`.
    pub(super) async fn journal_command(&mut self, command: &str, refused: Option<&str>) {
        let Some(journal) = self.journal() else {
            return;
        };
        let request_id = self.asking.clone().unwrap_or_default();
        let command = command.to_string();
        let body = match refused {
            None => sven_journal::Body::CommandAccepted {
                request_id,
                command,
            },
            Some(reason) => sven_journal::Body::CommandRefused {
                request_id,
                command,
                reason: reason.to_string(),
            },
        };
        sven_frontend::journal::record_body(&journal, body).await;
    }

    /// Opens the live session on the conversation kept so far.
    pub(super) async fn open_controller(
        &mut self,
        model: ModelConfig,
    ) -> anyhow::Result<SessionController> {
        let dir = self.conversation_dir()?;
        // The host's configuration, with what its environment lends now.
        let config = self.context.environment.merged(&self.context.config);
        let mut runtime = session_runtime(
            &config,
            &dir,
            self.context.hosted,
            self.context.shared_workdir,
        )?;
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
        // Its documents keep to the host's budget, shared likewise.
        runtime.document_budget = Some(Arc::clone(&self.context.document_budget));
        // Its memory store is the host's, opened once for all of them.
        runtime.memory_stores = self.context.memory_stores.clone();
        let mut options = SessionOptions::new(
            attachments::for_session(&config, self.id, &dir),
            runtime,
            self.events_tx.clone(),
        );
        options.journal = self.journal();
        // A tool that asks first asks the person at the server.
        options.permission_requester = Some(Arc::new(RemoteApprovals {
            session_id: self.id,
            pending: self.approvals.clone(),
            ask: self.context.asks.clone(),
            timeout: APPROVAL_TIMEOUT,
            turn: self.turn.clone(),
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
