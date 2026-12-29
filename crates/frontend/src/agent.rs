// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Background agent task and request/event channel types.
//!
//! This module is shared by Sven frontends. It provides the
//! `AgentRequest` enum and the `kernel_session_task` that drives a kernel
//! session through the [`SessionController`] and bridges `UiEvent`s back to
//! the existing [`AgentEvent`] renderers.

use std::sync::Arc;

use sven_bootstrap::Config;
use sven_bootstrap::{McpManager, RuntimeContext};
use sven_model_drivers::ModelConfig;
use sven_vocab::{AgentMode, ApprovalMode};

use crate::controller::{Gates, ProviderFactory, SessionController, SessionOptions, SessionSpec};
use sven_machines::AgentEvent;
use sven_mcp_client::McpEvent;
use sven_model::{CompletionRequest, Message, ModelProvider};
use sven_session_store::make_title;
use sven_tools_agent::QuestionRequest;
use sven_turn::TurnLimits;
use sven_workspace::{SharedAgents, SharedSkills};
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::{debug, warn};

/// Request sent from a frontend to the background agent task.
///
/// All model overrides carry an already-resolved `ModelConfig`. The frontend
/// resolves the config via `sven_model_drivers::resolve_model_from_config`; the agent
/// task only calls `sven_model_drivers::from_config` to instantiate the provider,
/// never re-derives which model to use.
#[derive(Debug)]
pub enum AgentRequest {
    /// Submit a new user message (normal flow).
    Submit {
        content: String,
        /// Pre-resolved model config; agent calls `from_config` to instantiate.
        model_override: Option<ModelConfig>,
        mode_override: Option<AgentMode>,
    },
    /// Steer the running turn with a message the person sent while it runs:
    /// the turn takes it at its next safe point and says so with
    /// `AgentEvent::Steered`. A turn that ends first never takes it, and the
    /// frontend sends it as the next message.
    Steer { content: String },
    /// Stop one tool call of the running turn, by the model's id for it: it
    /// is answered as cancelled and the turn goes on.
    CancelTool { call_id: String },
    /// Replace conversation history and submit (edit-and-resubmit flow).
    Resubmit {
        messages: Vec<Message>,
        new_user_content: String,
        /// Pre-resolved model config; agent calls `from_config` to instantiate.
        model_override: Option<ModelConfig>,
        mode_override: Option<AgentMode>,
    },
    /// Pre-load conversation history (resume flow). Does not trigger a model
    /// call; the agent is just primed for the next submission.
    LoadHistory(Vec<Message>),
    /// Generate a short chat title from the first user message (LLM, low
    /// max_tokens, no tools). Result is sent as `AgentEvent::TitleGenerated`.
    GenerateTitle { user_text: String },
    /// Refresh MCP tools from the manager (e.g. when ToolsChanged fires).
    RefreshMcpTools,
    /// Compact the conversation now (`/compact`). The answer is a
    /// `ContextCompacted` event carrying the summary, then `TurnComplete`.
    Compact,
    /// A `/goal` command for the session's standing goal. The answer is a
    /// `GoalUpdated` event; when the person waits for it (`awaits_answer`:
    /// sent with no answer open) it ends with `TurnComplete`, or with the
    /// goal's own end when it starts work.
    Goal {
        command: sven_vocab::goal::GoalCommand,
        awaits_answer: bool,
    },
    /// `/report [note]`: keep the person's report in the journal
    /// (`SessionController::report`) and, when no turn runs (`idle`), start
    /// its diagnosis now. A failure comes back as an `Error` event.
    Report { note: String, idle: bool },
    /// The person marked a file the conversation changed as reviewed
    /// (`SessionController::mark_reviewed`). A failure comes back as an
    /// `Error` event.
    MarkReviewed {
        path: String,
        sha256: Option<String>,
    },
    /// A person's loop command for the conversation's loop (SL-SPEC-014
    /// TRM-4); `reply` says how it went. Refused where the session has no
    /// loop host.
    Loop {
        action: sven_control::loops::LoopAction,
        reply: oneshot::Sender<Result<(), String>>,
    },
    /// `/share`: share this session with the server the person is signed in
    /// to, from its first entry (SL-SPEC-004 TUI-33), through the launch's
    /// [`JournalSharer`]. `reply` gets what to tell the person, or why not.
    Share {
        reply: oneshot::Sender<Result<String, String>>,
    },
}

/// How a person's session is launched: what the command line says about the
/// requests it sends, the same things a headless run is given, so an
/// interactive session and a headless run of the same task put the same
/// request to the model apart from what the person types.
#[derive(Debug, Clone, Default)]
pub struct SessionLaunch {
    /// Text appended to the system prompt (`--append-system-prompt`).
    pub append_system_prompt: Option<String>,
    /// How every request is sampled (`--temperature`, `--top-p`, `--top-k`,
    /// `--seed`, `--logprobs`).
    pub decoding: sven_turn::Decoding,
    /// The wall-clock the session is given (`--run-timeout`): the model is
    /// told how much of it is left, as in a headless run.
    pub run_timeout: Option<std::time::Duration>,
    /// Where each conversation's journal is kept (`journal::open_in`);
    /// `None` keeps none.
    pub journal_root: Option<std::path::PathBuf>,
    /// The conversation this task runs, which its journal is named by: each
    /// session's task is launched with its own id, so the record follows the
    /// session the person switches to.
    pub conversation: Option<String>,
    /// Told of each journal the launch opens, with its conversation: how a
    /// terminal that records its sessions on a server follows the session
    /// the person switches to.
    pub observe_journal: Option<JournalObserver>,
    /// Shares a conversation with the server the person is signed in to
    /// (`/share`); `None` where there is none to share with.
    pub share_journal: Option<JournalSharer>,
    /// The conversation's loop that the session's `loop` tool works on; the
    /// surface that holds one gives it (SL-SPEC-014 PRO-6).
    pub conversation_loop: Option<std::sync::Arc<dyn sven_bootstrap::loop_tool::ConversationLoop>>,
    /// Opens the loop host of each conversation the launch runs: the terminal
    /// holds its conversation's loop itself (SL-SPEC-014 TRM-8). Its
    /// `conversation_loop` is then the host's.
    pub loop_hosting: Option<crate::loop_hosting::LoopHosting>,
    /// The store of the servers' guidance the session reads, when the
    /// surface holds one; else the session makes its own.
    pub server_instructions: Option<sven_turn::server_instructions::SharedServerInstructions>,
    /// Told how the session's tool-server barrier goes, when the surface
    /// wants to know when the servers' tools joined the session.
    pub servers_settled: Option<sven_bootstrap::SettledProbe>,
    /// How long the session's tool servers are waited for, from their
    /// connect; `None` is [`crate::MCP_TOOLS_WAIT_MS`].
    pub mcp_tools_wait_ms: Option<u64>,
}

/// Shares a conversation, named by its id, with the server the person is
/// signed in to, from its first entry (SL-SPEC-004 TUI-33). The future
/// answers what to tell the person, or why it was not shared.
#[derive(Clone)]
pub struct JournalSharer(pub std::sync::Arc<ShareJournal>);

/// What a [`JournalSharer`] calls.
pub type ShareJournal = dyn Fn(
        String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>
    + Send
    + Sync;

impl std::fmt::Debug for JournalSharer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JournalSharer")
    }
}

/// A function told of each journal a launch opens (`SessionLaunch`). It runs
/// on the session's task as the journal opens, so it must not block: it
/// starts work of its own and returns.
#[derive(Clone)]
pub struct JournalObserver(pub std::sync::Arc<ObserveJournal>);

/// What a [`JournalObserver`] calls: the conversation, and its journal.
pub type ObserveJournal = dyn Fn(&str, &sven_journal::Journal) + Send + Sync;

impl std::fmt::Debug for JournalObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JournalObserver")
    }
}

/// Lightweight helper to generate a title from a given model configuration.
async fn generate_title(
    title_model: &dyn ModelProvider,
    user_text: &str,
    limits: TurnLimits,
) -> Option<String> {
    const TITLE_MAX_TOKENS: u32 = 50;

    let req = CompletionRequest {
        messages: vec![
            Message::system(
                "Generate a very short conversation title (3-5 words, no quotes). Reply with only the title.",
            ),
            Message::user(user_text.trim()),
        ],
        tools: vec![],
        stream: true,
        cache_key: None,
        max_output_tokens_override: Some(TITLE_MAX_TOKENS),
        core_tool_count: 0,
        response_format: None,
        ..Default::default()
    };

    match sven_turn::complete_text(title_model, req, limits).await {
        Ok(text) => {
            let title = text.trim().trim_matches('"').trim();
            (!title.is_empty()).then(|| title.to_string())
        }
        Err(e) => {
            warn!(error = %e, "title generation failed");
            None
        }
    }
}

// ── Kernel session task ───────────────────────────────────────────────────────

/// Optional test seam: supply the MCP tool set a `RefreshMcpTools` request
/// installs. Production passes `None` and the tools are pulled from the live
/// [`McpManager`].
type McpToolsSource = Box<dyn Fn() -> Vec<Arc<dyn sven_tool_api::Tool>> + Send + Sync>;

/// Tells the frontend the session cannot go on, and ends the answer it may
/// be waiting for: an error is a diagnostic, never the end of a turn, so a
/// failure that leaves no turn running says so with `TurnComplete` too.
async fn end_with_error(tx: &mpsc::Sender<AgentEvent>, message: String) {
    let _ = tx.send(AgentEvent::Error(message)).await;
    let _ = tx.send(AgentEvent::TurnComplete).await;
}

/// Background task that owns an HSM-kernel session and forwards its
/// [`AgentEvent`] stream back to the frontend.
///
/// Opens a [`SessionController`] session for the requested mode, which wraps
/// it in the shared [`sven_bootstrap::KernelAgentSession`] adapter: the
/// adapter subscribes to the kernel's outward observation bus and bridges
/// `UiEvent`s into the existing [`AgentEvent`] renderers, plus relays kernel
/// `AskUser` / approval prompts to the frontend's [`QuestionRequest`] modal
/// channel. The TUI therefore consumes the same `AgentEvent` contract as every
/// other surface.
///
/// The startup model is passed as an already-resolved `ModelConfig` (the
/// frontend applied the CLI `--model` override before spawning). Per-message
/// model overrides in `AgentRequest` variants are also pre-resolved
/// `ModelConfig` values; this task tracks the current one so title generation
/// uses the active model.
///
/// `cancel_handle` is a shared slot holding the sender half of a per-submission
/// cancellation channel; it is wired into the kernel session at build time so
/// the frontend can interrupt the in-flight turn.
#[allow(clippy::too_many_arguments)]
pub async fn kernel_session_task(
    config: Arc<Config>,
    startup_model_cfg: ModelConfig,
    mode: AgentMode,
    approval: ApprovalMode,
    rx: mpsc::Receiver<AgentRequest>,
    tx: mpsc::Sender<AgentEvent>,
    question_tx: mpsc::Sender<QuestionRequest>,
    cancel_handle: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    shared_skills: SharedSkills,
    shared_agents: SharedAgents,
    mcp_manager_tx: Option<oneshot::Sender<(Arc<McpManager>, mpsc::Receiver<McpEvent>)>>,
    launch: SessionLaunch,
) {
    run_kernel_session_task(
        config,
        startup_model_cfg,
        mode,
        approval,
        rx,
        tx,
        question_tx,
        cancel_handle,
        shared_skills,
        shared_agents,
        mcp_manager_tx,
        launch,
        None,
        None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_kernel_session_task(
    config: Arc<Config>,
    startup_model_cfg: ModelConfig,
    mode: AgentMode,
    approval: ApprovalMode,
    mut rx: mpsc::Receiver<AgentRequest>,
    tx: mpsc::Sender<AgentEvent>,
    question_tx: mpsc::Sender<QuestionRequest>,
    cancel_handle: Arc<Mutex<Option<oneshot::Sender<()>>>>,
    shared_skills: SharedSkills,
    shared_agents: SharedAgents,
    mcp_manager_tx: Option<oneshot::Sender<(Arc<McpManager>, mpsc::Receiver<McpEvent>)>>,
    launch: SessionLaunch,
    provider_factory: Option<ProviderFactory>,
    mcp_tools_source: Option<McpToolsSource>,
) {
    // Reuses the caller's already-discovered skills/agents (the TUI discovers
    // them once at startup) instead of re-walking the search hierarchy here.
    // The scan runs programs (`git`) and reads the disk, so it runs on a
    // blocking worker: no task of the surface's runtime waits for it
    // (SL-SPEC-012 RSP-11).
    let mut runtime = match tokio::task::spawn_blocking(move || {
        RuntimeContext::auto_detect_with(
            sven_workspace::find_project_root().ok(),
            shared_skills,
            shared_agents,
        )
    })
    .await
    {
        Ok(runtime) => runtime,
        Err(e) => {
            end_with_error(&tx, format!("the project's context could not be read: {e}")).await;
            return;
        }
    };
    runtime.append_system_prompt = launch.append_system_prompt;
    runtime.server_instructions = launch.server_instructions;
    runtime.servers_settled = launch.servers_settled;
    runtime.time_budget = launch.run_timeout.map(sven_turn::TimeBudget::starting_now);
    let title_limits = config.agent.turn_limits();
    let mut options = SessionOptions::new(config, runtime, tx.clone());
    options.decoding = launch.decoding;
    options.conversation_loop = launch.conversation_loop;
    // A session opens in the background of its surface, so the first turn
    // is made with the tools of every server that answers within the bound.
    // With deferred disclosure the session does not wait: the bound is the
    // one its settle barrier holds, which the discovery tool waits on and
    // which loads the tools the servers' guidance names when they answer
    // (SL-SPEC-012 RSP-12).
    options.wait_for_mcp_tools_ms =
        Some(launch.mcp_tools_wait_ms.unwrap_or(crate::MCP_TOOLS_WAIT_MS));
    options.journal = match launch.journal_root.clone().zip(launch.conversation.clone()) {
        Some((root, conversation)) => {
            tokio::task::spawn_blocking(move || crate::journal::open_in(&root, &conversation))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    // The conversation's loop is held by a host of its own, when the
    // surface has one and the conversation has a journal to keep it in. The
    // session's events pass the host on the way to the surface.
    let provider_slot: crate::loop_hosting::ProviderSlot = Arc::default();
    let goal_slot: crate::loop_hosting::GoalSlot = Arc::default();
    let hosted = launch
        .loop_hosting
        .as_ref()
        .zip(options.journal.clone())
        .zip(launch.conversation.clone())
        .and_then(|((hosting, journal), conversation)| {
            (hosting.0)(crate::loop_hosting::LoopSeed {
                conversation,
                journal,
                events: tx.clone(),
                workspace: std::env::current_dir().unwrap_or_default(),
                config: Arc::clone(&options.config),
                provider: Arc::clone(&provider_slot),
                goal: Arc::clone(&goal_slot),
            })
        });
    let (host, mut loop_calls) = match hosted {
        Some(link) => (Some(link.host), Some(link.calls)),
        None => (None, None),
    };
    if let Some(host) = &host {
        options.conversation_loop = Some(host.port());
        options.runtime.loop_block = Some(host.block());
        options.events = observed_by(Arc::clone(host), &tx);
    }
    if let (Some(observe), Some(journal), Some(conversation)) = (
        &launch.observe_journal,
        &options.journal,
        launch.conversation.as_deref(),
    ) {
        (observe.0)(conversation, journal);
    }
    let share_journal = launch.share_journal.clone();
    let shared_conversation = options.journal.as_ref().and(launch.conversation.clone());
    options.approval = approval;
    options.gates = Gates::Modal(question_tx);
    options.abort_slot = Some(cancel_handle);
    options.provider_factory = provider_factory;

    // Open the initial session. Its MCP manager is the one reused across
    // every later rebuild and handed to the frontend below.
    let spec = SessionSpec::for_mode(mode, startup_model_cfg.clone());
    let (mut session, mcp_event_rx) = match SessionController::open(options, spec, Vec::new()).await
    {
        Ok(opened) => opened,
        Err(e) => {
            end_with_error(&tx, format!("{e:#}")).await;
            return;
        }
    };

    // Unblock the TUI's `mcp_rx.await` by sending the manager immediately.
    // Without this the render loop never starts (blank screen).
    if let Some(mcp_tx) = mcp_manager_tx {
        let _ = mcp_tx.send((session.mcp_manager(), mcp_event_rx));
    }

    let refresh_slots = |session: &SessionController| {
        *provider_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = session.side_model().ok();
        *goal_slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = session.current_goal();
    };
    refresh_slots(&session);

    // Title generation uses the model the session currently runs.
    loop {
        let req = tokio::select! {
            // A person's request goes before the loop's next prompt (STR-2).
            biased;
            req = rx.recv() => match req {
                Some(req) => req,
                None => break,
            },
            Some(call) = next_call(&mut loop_calls) => {
                match call {
                    crate::loop_hosting::LoopCall::Prompt(notice) => {
                        if let Err(e) = session.notify(notice, true).await {
                            end_with_error(&tx, e.to_string()).await;
                            break;
                        }
                    }
                    crate::loop_hosting::LoopCall::Stop => {
                        session.cancel().await;
                    }
                }
                continue;
            }
        };
        if let (Some(host), true) = (&host, writes(&req)) {
            host.person_wrote();
        }
        refresh_slots(&session);
        match req {
            AgentRequest::Submit {
                content,
                model_override,
                mode_override,
            } => {
                debug!(
                    msg_len = content.len(),
                    "kernel task: posting UserMessage (Submit)"
                );
                // A mid-session mode/model change is honoured by rebuilding
                // the kernel with the new policy/provider, seeded with the
                // history accumulated so far so context carries across.
                if let Err(e) = session.submit(content, mode_override, model_override).await {
                    end_with_error(&tx, e.to_string()).await;
                    break;
                }
            }

            AgentRequest::Resubmit {
                messages,
                new_user_content,
                model_override,
                mode_override,
            } => {
                debug!("kernel task: resubmit");
                // `messages` is the frontend's authoritative reconstructed
                // history (it supports edit-resubmit). The next turn must see
                // exactly it.
                if let Err(e) = session
                    .resubmit(messages, new_user_content, mode_override, model_override)
                    .await
                {
                    end_with_error(&tx, e.to_string()).await;
                    break;
                }
            }

            AgentRequest::CancelTool { call_id } => {
                if !session.cancel_tool(&call_id) {
                    debug!(%call_id, "no such tool call is running");
                }
            }

            AgentRequest::Steer { content } => {
                if !session.steer(content, Vec::new()).await {
                    end_with_error(&tx, "the agent session has stopped".into()).await;
                    break;
                }
            }

            AgentRequest::LoadHistory(messages) => {
                debug!(
                    n = messages.len(),
                    "kernel task: load history (seeding store)"
                );
                session.seed_history(messages);
            }

            AgentRequest::GenerateTitle { user_text } => {
                let title_model = session.side_model();
                let event_tx = tx.clone();
                let limits = title_limits.clone();
                tokio::spawn(async move {
                    let title = match title_model {
                        Ok(model) => generate_title(model.as_ref(), &user_text, limits).await,
                        Err(e) => {
                            warn!(error = %e, "title model init failed");
                            None
                        }
                    };
                    let final_title = title.unwrap_or_else(|| make_title(&user_text));
                    let _ = event_tx.send(AgentEvent::TitleGenerated(final_title)).await;
                });
            }

            AgentRequest::Compact => match session.compact().await {
                Ok(()) => {}
                Err(e) => {
                    end_with_error(&tx, e.to_string()).await;
                    break;
                }
            },

            AgentRequest::Goal {
                command,
                awaits_answer,
            } => match session.goal(command, awaits_answer).await {
                Ok(()) => {}
                Err(e) => {
                    end_with_error(&tx, e.to_string()).await;
                    break;
                }
            },

            AgentRequest::Report { note, idle } => match session.report(note).await {
                Ok(()) if idle => session.diagnose_now(),
                Ok(()) => {}
                Err(e) => {
                    let _ = tx
                        .send(AgentEvent::Error(format!("not reported: {e}")))
                        .await;
                }
            },

            AgentRequest::Share { reply } => match (&share_journal, &shared_conversation) {
                // An upload can take a while: the session goes on meanwhile.
                (Some(share), Some(conversation)) => {
                    let sharing = (share.0)(conversation.clone());
                    tokio::spawn(async move {
                        let _ = reply.send(sharing.await);
                    });
                }
                (None, _) => {
                    let _ = reply.send(Err(
                        "not signed in to a server; run `sven auth login --server URL` first"
                            .into(),
                    ));
                }
                (Some(_), None) => {
                    let _ = reply.send(Err("this session keeps no journal to share".into()));
                }
            },

            AgentRequest::Loop { action, reply } => match &host {
                Some(host) => {
                    let host = Arc::clone(host);
                    tokio::spawn(async move {
                        let _ = reply.send(host.command(action).await);
                    });
                }
                None => {
                    let _ = reply.send(Err(NO_LOOP_HOST.into()));
                }
            },

            AgentRequest::MarkReviewed { path, sha256 } => {
                if let Err(e) = session.mark_reviewed(path, sha256).await {
                    let _ = tx
                        .send(AgentEvent::Error(format!("not marked reviewed: {e}")))
                        .await;
                }
            }

            AgentRequest::RefreshMcpTools => {
                // Hot-swap the live tool registry's MCP tools so tools that
                // appeared after startup become usable mid-session without a
                // rebuild. The test seam supplies a fixed set; production pulls
                // the current set from the shared McpManager.
                match &mcp_tools_source {
                    Some(source) => session.tool_registry().replace_mcp_tools(source()),
                    None => session.refresh_mcp_tools().await,
                }
            }
        }
    }
}

const NO_LOOP_HOST: &str = "this session holds no loop of its own";

/// Whether a request is the person writing to the conversation: the loop's
/// next prompt says so (STR-3).
fn writes(request: &AgentRequest) -> bool {
    matches!(
        request,
        AgentRequest::Submit { .. } | AgentRequest::Resubmit { .. } | AgentRequest::Steer { .. }
    )
}

/// The next call of the loop host, or never when the session has none.
async fn next_call(
    calls: &mut Option<mpsc::UnboundedReceiver<crate::loop_hosting::LoopCall>>,
) -> Option<crate::loop_hosting::LoopCall> {
    match calls {
        Some(calls) => calls.recv().await,
        None => std::future::pending().await,
    }
}

/// A sink for the session's events that lets the loop host see each one on
/// its way to `onward`, in order.
fn observed_by(
    host: Arc<dyn crate::loop_hosting::LoopHostHandle>,
    onward: &mpsc::Sender<AgentEvent>,
) -> mpsc::Sender<AgentEvent> {
    let (sink, mut events) = mpsc::channel::<AgentEvent>(1024);
    let onward = onward.clone();
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            host.observe(&event);
            if onward.send(event).await.is_err() {
                return;
            }
        }
    });
    sink
}

#[cfg(test)]
mod startup_tests;

#[cfg(test)]
mod tests {
    //! Regression tests for the interactive fields the kernel session task must
    //! honour after retiring the legacy Agent loop: mid-session history seeding,
    //! mode override, model override, and MCP refresh. Each drives the real
    //! [`run_kernel_session_task`] via its request/event channels, injecting mock
    //! providers / MCP tools through the test seams.

    use std::sync::Arc;
    use std::time::Duration;

    use async_trait::async_trait;
    use serde_json::{json, Value};
    use sven_bootstrap::Config;
    use sven_model::{CompletionRequest, ResponseEvent};
    use sven_model_drivers::ModelConfig;
    use sven_model_mock::ScriptedMockProvider;
    use sven_tool_api::{policy::ApprovalPolicy, Tool, ToolCall, ToolOutput};
    use sven_vocab::AgentMode;
    use sven_workspace::{SharedAgents, SharedSkills};
    use tokio::sync::{mpsc, Mutex};
    use tokio::task::JoinHandle;

    use super::*;

    fn test_config() -> Arc<Config> {
        let mut c = Config::default();
        c.model.provider = "mock".into();
        c.model.name = "mock-model".into();
        Arc::new(c)
    }

    fn model_cfg(provider: &str, name: &str) -> ModelConfig {
        ModelConfig {
            provider: provider.to_string(),
            name: name.to_string(),
            base_url: None,
            ..ModelConfig::default()
        }
    }

    #[allow(clippy::type_complexity)]
    fn spawn_task(
        config: Arc<Config>,
        startup_model: ModelConfig,
        mode: AgentMode,
        provider_factory: Option<ProviderFactory>,
        mcp_tools_source: Option<McpToolsSource>,
    ) -> (
        mpsc::Sender<AgentRequest>,
        mpsc::Receiver<AgentEvent>,
        mpsc::Receiver<QuestionRequest>,
        JoinHandle<()>,
    ) {
        spawn_launched(
            config,
            startup_model,
            mode,
            provider_factory,
            mcp_tools_source,
            SessionLaunch::default(),
        )
    }

    #[allow(clippy::type_complexity)]
    fn spawn_launched(
        config: Arc<Config>,
        startup_model: ModelConfig,
        mode: AgentMode,
        provider_factory: Option<ProviderFactory>,
        mcp_tools_source: Option<McpToolsSource>,
        launch: SessionLaunch,
    ) -> (
        mpsc::Sender<AgentRequest>,
        mpsc::Receiver<AgentEvent>,
        mpsc::Receiver<QuestionRequest>,
        JoinHandle<()>,
    ) {
        let (req_tx, req_rx) = mpsc::channel::<AgentRequest>(16);
        let (event_tx, event_rx) = mpsc::channel::<AgentEvent>(256);
        let (question_tx, question_rx) = mpsc::channel::<QuestionRequest>(16);
        let cancel = Arc::new(Mutex::new(None));
        let handle = tokio::spawn(run_kernel_session_task(
            config,
            startup_model,
            mode,
            ApprovalMode::Auto,
            req_rx,
            event_tx,
            question_tx,
            cancel,
            SharedSkills::empty(),
            SharedAgents::empty(),
            None,
            launch,
            provider_factory,
            mcp_tools_source,
        ));
        (req_tx, event_rx, question_rx, handle)
    }

    /// Consume events until a `TurnComplete`, returning the concatenated
    /// assistant text of that turn.
    async fn turn_text(rx: &mut mpsc::Receiver<AgentEvent>) -> String {
        let mut text = String::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            match tokio::time::timeout_at(deadline, rx.recv()).await {
                Ok(Some(AgentEvent::TextDelta(d))) => text.push_str(&d),
                Ok(Some(AgentEvent::TextComplete(t))) => {
                    if text.is_empty() {
                        text = t;
                    }
                }
                Ok(Some(AgentEvent::TurnComplete)) => break,
                Ok(Some(_)) => continue,
                Ok(None) | Err(_) => break,
            }
        }
        text
    }

    /// Consume events until a `TurnComplete`, returning every event of the turn.
    async fn turn_events(rx: &mut mpsc::Receiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, rx.recv()).await {
            let done = matches!(ev, AgentEvent::TurnComplete);
            out.push(ev);
            if done {
                break;
            }
        }
        out
    }

    fn request_mentions(req: &CompletionRequest, needle: &str) -> bool {
        req.messages
            .iter()
            .any(|m| m.as_text().map(|t| t.contains(needle)).unwrap_or(false))
    }

    /// A launched session puts to the model what a headless run of the same
    /// prompt does: the appended system text, the time line on the user's
    /// turn, and the sampling it was given.
    #[tokio::test]
    async fn a_launched_session_sends_what_a_headless_run_sends() {
        let seen: Arc<std::sync::Mutex<Vec<CompletionRequest>>> = Arc::default();
        let record = Arc::clone(&seen);
        let factory: ProviderFactory = Box::new(move |_cfg, _mode| {
            let record = Arc::clone(&record);
            Some(Box::new(sven_model_mock::CallbackProvider::new(
                move |req| {
                    record.lock().unwrap().push(req.clone());
                    vec![ResponseEvent::TextDelta("ok".into()), ResponseEvent::Done]
                },
            )))
        });
        let sampling = sven_model::SamplingParams {
            temperature: Some(0.5),
            seed: Some(7),
            ..Default::default()
        };
        let launch = SessionLaunch {
            append_system_prompt: Some("APPENDED RULE".into()),
            decoding: sven_turn::Decoding {
                sampling,
                want_logprobs: true,
                top_logprobs: None,
                sampler_support: None,
            },
            run_timeout: Some(Duration::from_secs(600)),
            ..SessionLaunch::default()
        };
        let (req_tx, mut ev, _q, _h) = spawn_launched(
            test_config(),
            model_cfg("mock", "mock-model"),
            AgentMode::Agent,
            Some(factory),
            None,
            launch,
        );
        req_tx
            .send(AgentRequest::Submit {
                content: "do it".into(),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();
        turn_text(&mut ev).await;

        let seen = seen.lock().unwrap();
        let req = seen.first().expect("the model was asked");
        let system = req.messages[0].as_text().unwrap_or_default();
        assert!(system.contains("APPENDED RULE"), "{system}");
        let user = req.messages[1].as_text().unwrap_or_default();
        assert!(
            user.starts_with("do it\n\nTime: 0 of 10 min used"),
            "{user}"
        );
        assert!(
            seen.iter()
                .all(|r| r.sampling == sampling && r.want_logprobs),
            "{seen:?}"
        );
    }

    /// Each session's task records the journal of the conversation it was
    /// launched for, so the record follows the session the person is in.
    #[tokio::test]
    async fn a_sessions_task_records_the_journal_of_its_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let mut spawned = Vec::new();
        for conversation in ["first", "second"] {
            let factory: ProviderFactory =
                Box::new(|_, _| Some(Box::new(ScriptedMockProvider::always_text("ok"))));
            let launch = SessionLaunch {
                journal_root: Some(dir.path().to_path_buf()),
                conversation: Some(conversation.into()),
                ..SessionLaunch::default()
            };
            let (req_tx, mut ev, _q, h) = spawn_launched(
                test_config(),
                model_cfg("mock", "mock-model"),
                AgentMode::Agent,
                Some(factory),
                None,
                launch,
            );
            req_tx
                .send(AgentRequest::Submit {
                    content: format!("hello {conversation}"),
                    model_override: None,
                    mode_override: None,
                })
                .await
                .unwrap();
            turn_text(&mut ev).await;
            spawned.push((req_tx, h));
        }
        for conversation in ["first", "second"] {
            let entries = sven_journal::read(dir.path(), conversation).unwrap();
            let said: Vec<String> = sven_journal::chat(&entries, sven_journal::MAIN_THREAD)
                .into_iter()
                .filter_map(|item| match item {
                    sven_journal::ChatItem::Message {
                        content: sven_journal::Content::Inline { text },
                        ..
                    } => Some(text),
                    _ => None,
                })
                .collect();
            assert_eq!(said, [format!("hello {conversation}"), "ok".to_string()]);
        }
    }

    /// A terminal that records its sessions is told of each journal the
    /// launches open, with the conversation it records, so the record
    /// follows the session the person switches to.
    #[tokio::test]
    async fn the_observer_is_told_of_each_journal_a_launch_opens() {
        let dir = tempfile::tempdir().unwrap();
        let told: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let seen = Arc::clone(&told);
        let observer = JournalObserver(Arc::new(move |conversation, journal| {
            assert_eq!(journal.conversation(), conversation);
            seen.lock().unwrap().push(conversation.to_string());
        }));
        let mut spawned = Vec::new();
        for conversation in ["first", "second"] {
            let factory: ProviderFactory =
                Box::new(|_, _| Some(Box::new(ScriptedMockProvider::always_text("ok"))));
            let launch = SessionLaunch {
                journal_root: Some(dir.path().to_path_buf()),
                conversation: Some(conversation.into()),
                observe_journal: Some(observer.clone()),
                ..SessionLaunch::default()
            };
            let (req_tx, mut ev, _q, h) = spawn_launched(
                test_config(),
                model_cfg("mock", "mock-model"),
                AgentMode::Agent,
                Some(factory),
                None,
                launch,
            );
            req_tx
                .send(AgentRequest::Submit {
                    content: "hello".into(),
                    model_override: None,
                    mode_override: None,
                })
                .await
                .unwrap();
            turn_text(&mut ev).await;
            spawned.push((req_tx, h));
        }
        assert_eq!(*told.lock().unwrap(), ["first", "second"]);
    }

    // ── A conversation title is asked of the session's own model ────────────

    /// The person's first message is what a title is made from, so it goes to
    /// the provider the session is configured with and to no other: never a
    /// public endpoint the person did not configure.
    #[tokio::test]
    async fn a_title_is_asked_of_the_sessions_configured_model_only() {
        let asked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
        let seen = Arc::clone(&asked);
        let factory: ProviderFactory = Box::new(move |cfg, _mode| {
            seen.lock()
                .unwrap()
                .push(format!("{}/{}", cfg.provider, cfg.name));
            Some(Box::new(ScriptedMockProvider::new(vec![vec![
                ResponseEvent::TextDelta("Configured Model Title".into()),
                ResponseEvent::Done,
            ]])) as Box<dyn ModelProvider>)
        });
        let (req_tx, mut ev, _q, _h) = spawn_task(
            test_config(),
            model_cfg("mock", "mock-model"),
            AgentMode::Agent,
            Some(factory),
            None,
        );

        req_tx
            .send(AgentRequest::GenerateTitle {
                user_text: "a private first message".into(),
            })
            .await
            .unwrap();
        let title = loop {
            match tokio::time::timeout(Duration::from_secs(15), ev.recv()).await {
                Ok(Some(AgentEvent::TitleGenerated(title))) => break title,
                Ok(Some(_)) => {}
                other => panic!("no title event: {other:?}"),
            }
        };

        assert_eq!(title, "Configured Model Title");
        let asked = asked.lock().unwrap();
        assert!(
            asked.iter().all(|model| model == "mock/mock-model"),
            "only the configured model may be asked: {asked:?}"
        );
    }

    // ── Behaviour 1: history seeding on Resubmit ───────────────────────────────

    /// On `Resubmit`, the next turn must stream against the frontend's edited
    /// history - the replaced content must be gone and the edited content
    /// present. A single provider (no mode/model change → no rebuild) records
    /// the exact request it saw.
    #[tokio::test]
    async fn resubmit_seeds_edited_history_into_next_turn() {
        let provider = ScriptedMockProvider::new(vec![
            vec![ResponseEvent::TextDelta("ack1".into()), ResponseEvent::Done],
            vec![ResponseEvent::TextDelta("ack2".into()), ResponseEvent::Done],
        ]);
        let last_request = Arc::clone(&provider.last_request);
        // The provider is consumed by the single initial build; hand it out once.
        let slot: Arc<std::sync::Mutex<Option<Box<dyn ModelProvider>>>> =
            Arc::new(std::sync::Mutex::new(Some(Box::new(provider))));
        let factory: ProviderFactory = Box::new(move |_cfg, _mode| slot.lock().unwrap().take());

        let (req_tx, mut ev, _q, _h) = spawn_task(
            test_config(),
            model_cfg("mock", "mock-model"),
            AgentMode::Agent,
            Some(factory),
            None,
        );

        req_tx
            .send(AgentRequest::Submit {
                content: "ORIGINAL question".into(),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();
        turn_text(&mut ev).await;

        req_tx
            .send(AgentRequest::Resubmit {
                messages: vec![
                    Message::user("EDITED question"),
                    Message::assistant("prior answer"),
                ],
                new_user_content: "follow up".into(),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();
        turn_text(&mut ev).await;

        let req = last_request
            .lock()
            .unwrap()
            .clone()
            .expect("a request was sent");
        assert!(
            request_mentions(&req, "EDITED question"),
            "next turn must see the edited history: {:?}",
            req.messages
        );
        assert!(
            !request_mentions(&req, "ORIGINAL question"),
            "replaced history must be absent from the next turn: {:?}",
            req.messages
        );
        // The edited history replaces the turns, never the system prompt.
        assert_eq!(
            req.messages.first().map(|m| m.role.clone()),
            Some(sven_model::Role::System),
            "the next turn must still carry the system prompt: {:?}",
            req.messages
        );
    }

    // ── Behaviour 2: mode override (Plan blocks writes) ────────────────────────

    /// Drive one turn whose provider proposes a `write_file`, under the given
    /// mode override, and report whether the file was actually written.
    async fn write_happens_under(mode_override: Option<AgentMode>) -> bool {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("mode_probe.txt");
        let args = json!({
            "path": target.to_string_lossy(),
            "text": "written",
            "append": false,
        })
        .to_string();
        let factory: ProviderFactory = Box::new(move |_cfg, _mode| {
            Some(Box::new(ScriptedMockProvider::tool_then_text(
                "call-w",
                "write_file",
                args.clone(),
                "done",
            )))
        });

        let (req_tx, mut ev, _q, _h) = spawn_task(
            test_config(),
            model_cfg("mock", "mock-model"),
            AgentMode::Agent,
            Some(factory),
            None,
        );
        req_tx
            .send(AgentRequest::Submit {
                content: "please write".into(),
                model_override: None,
                mode_override,
            })
            .await
            .unwrap();
        turn_events(&mut ev).await;
        target.exists()
    }

    /// `mode_override = Plan` must run the turn in plan mode, where the kernel
    /// forbids `WriteFile`; agent mode executes the same call.
    #[tokio::test]
    async fn mode_override_plan_blocks_write_while_agent_allows() {
        assert!(
            write_happens_under(Some(AgentMode::Agent)).await,
            "agent mode must execute the write_file call"
        );
        assert!(
            !write_happens_under(Some(AgentMode::Plan)).await,
            "plan mode must block the write_file call"
        );
    }

    // ── Behaviour 3: model override switches provider ──────────────────────────

    /// A `model_override` must re-drive generation through the new provider, not
    /// merely relabel the title model.
    #[tokio::test]
    async fn model_override_switches_generation_provider() {
        let factory: ProviderFactory = Box::new(|cfg: &ModelConfig, _mode| {
            let reply = if cfg.name == "model-b" {
                "REPLY_FROM_B"
            } else {
                "REPLY_FROM_A"
            };
            Some(Box::new(ScriptedMockProvider::always_text(reply)))
        });

        let (req_tx, mut ev, _q, _h) = spawn_task(
            test_config(),
            model_cfg("mock", "model-a"),
            AgentMode::Agent,
            Some(factory),
            None,
        );

        req_tx
            .send(AgentRequest::Submit {
                content: "hi".into(),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();
        let t1 = turn_text(&mut ev).await;
        assert!(
            t1.contains("REPLY_FROM_A"),
            "turn 1 uses provider A: {t1:?}"
        );

        req_tx
            .send(AgentRequest::Submit {
                content: "again".into(),
                model_override: Some(model_cfg("mock", "model-b")),
                mode_override: None,
            })
            .await
            .unwrap();
        let t2 = turn_text(&mut ev).await;
        assert!(
            t2.contains("REPLY_FROM_B"),
            "model override must switch to provider B, got: {t2:?}"
        );
    }

    // ── Behaviour 5: a goal is decided by its check command ────────────────────

    /// The goal's check runs as a real command in the session's project:
    /// one that exits 0 completes the goal, verified; one that fails keeps
    /// it going until its turns run out - never done. Either way the person
    /// sees one answer, ended once.
    #[tokio::test]
    async fn a_goal_is_decided_by_its_check_command() {
        use sven_vocab::goal::{Goal, GoalCheck, GoalCommand, GoalStatus};
        for (program, expected) in [
            ("true", GoalStatus::Completed),
            ("false", GoalStatus::BudgetExhausted),
        ] {
            let factory: ProviderFactory = Box::new(|_cfg, _mode| {
                Some(Box::new(ScriptedMockProvider::always_text("working on it")))
            });
            let (req_tx, mut ev, _q, _h) = spawn_task(
                test_config(),
                model_cfg("mock", "mock-model"),
                AgentMode::Agent,
                Some(factory),
                None,
            );
            let mut goal = Goal::new(
                "goal-1".into(),
                "make the check pass".into(),
                Some(2),
                Some(GoalCheck {
                    argv: vec![program.into()],
                    timeout_secs: 30,
                }),
            );
            goal.status = GoalStatus::Paused;
            req_tx
                .send(AgentRequest::Goal {
                    command: GoalCommand::Restore {
                        goal: Box::new(goal),
                    },
                    awaits_answer: false,
                })
                .await
                .unwrap();
            req_tx
                .send(AgentRequest::Goal {
                    command: GoalCommand::Resume,
                    awaits_answer: true,
                })
                .await
                .unwrap();
            let events = turn_events(&mut ev).await;
            let last = events
                .iter()
                .rev()
                .find_map(|e| match e {
                    AgentEvent::GoalUpdated(update) => update.goal.clone(),
                    _ => None,
                })
                .expect("the goal is announced");
            assert_eq!(last.status, expected, "{program}: {events:?}");
            assert_eq!(last.verified, expected == GoalStatus::Completed);
            let ends = events
                .iter()
                .filter(|e| matches!(e, AgentEvent::TurnComplete))
                .count();
            assert_eq!(ends, 1, "{program}: one answer, ended once");
        }
    }

    // ── Behaviour 4: MCP refresh makes a new tool usable ───────────────────────

    struct FakeMcpTool;

    #[async_trait]
    impl Tool for FakeMcpTool {
        fn name(&self) -> &str {
            "mcp_refreshed_tool"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "a tool that only exists after an MCP refresh"
        }
        fn parameters_schema(&self) -> Value {
            json!({ "type": "object", "properties": {} })
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        fn is_mcp(&self) -> bool {
            true
        }
        async fn execute(&self, _call: &ToolCall) -> ToolOutput {
            ToolOutput::ok("call-m", "REFRESHED_TOOL_OK")
        }
    }

    /// After `RefreshMcpTools`, a newly-available MCP tool must be usable in the
    /// next turn (executed by the live registry, not rejected as unknown).
    #[tokio::test]
    async fn refresh_mcp_tools_makes_new_tool_usable() {
        let factory: ProviderFactory = Box::new(|_cfg, _mode| {
            Some(Box::new(ScriptedMockProvider::tool_then_text(
                "call-m",
                "mcp_refreshed_tool",
                "{}",
                "done",
            )))
        });
        let mcp_tools: McpToolsSource = Box::new(|| vec![Arc::new(FakeMcpTool) as Arc<dyn Tool>]);

        let (req_tx, mut ev, _q, _h) = spawn_task(
            test_config(),
            model_cfg("mock", "mock-model"),
            AgentMode::Agent,
            Some(factory),
            Some(mcp_tools),
        );

        req_tx.send(AgentRequest::RefreshMcpTools).await.unwrap();
        req_tx
            .send(AgentRequest::Submit {
                content: "use the tool".into(),
                model_override: None,
                mode_override: None,
            })
            .await
            .unwrap();

        let events = turn_events(&mut ev).await;
        let finished: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::ToolCallFinished {
                    tool_name,
                    output,
                    is_error,
                    ..
                } if tool_name == "mcp_refreshed_tool" => Some((output.clone(), *is_error)),
                _ => None,
            })
            .collect();
        assert!(
            finished
                .iter()
                .any(|(output, is_error)| !is_error && output.contains("REFRESHED_TOOL_OK")),
            "refreshed MCP tool must execute successfully, got: {finished:?}"
        );
    }
}
