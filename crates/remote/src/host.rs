// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! `sven rc`: this machine's agent sessions, run for a remote-control server.
//!
//! Three kinds of task, connected only by channels:
//!
//! * the **command loop** reads the server's command stream (reconnecting
//!   with backoff from the last command it took) and routes each command to
//!   its session, starting the session's actor on first sight;
//! * one **session actor** per session owns that session's controller,
//!   handles its commands one at a time and forwards its events;
//! * the **uploader** batches every session's events, numbers them, and
//!   uploads them in order, retrying a batch until the server stores it.
//!
//! A session actor that fails reports the failure as a session event and
//! keeps serving; nothing one session does can stop another.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use sven_bootstrap::Config;
use sven_control::{ControlEvent, SessionState};
use sven_frontend::SessionController;
use sven_machines::AgentEvent;
use sven_model::Message;
use sven_vocab::goal::Goal;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::approvals::{PendingApprovals, TurnAuthority};
use crate::client::RemoteClient;
use crate::console::WAITING_LINE;
use crate::login::RemoteLogin;
use crate::sessions::{opening, SessionStore, CONTINUE_INTERRUPTED};
use answers::{sleep_until, Answers};
use commands::NoticeTurn;
use loop_port::Porting;
use loop_turns::Turning;
use loops::{Commanding, Revising};
use upload::Upload;

mod activity;
mod answers;
mod attachments;
mod commands;
mod context;
mod conversation;
use context::SessionContext;
mod conversation_files;
pub use conversation_files::ShareReach;
mod describe;
mod early_opening;
mod environment;
mod hosted;
mod inbox;
mod instincts;
mod journaling;
pub(crate) mod journals;
mod keeping;
mod link;
mod local;
mod loop_port;
mod loop_run;
mod loop_turns;
mod loops;
mod mentions;
mod offers;
mod opening;
mod preview;
mod questions;
mod router;
mod services;
mod session_command;
mod session_state;
use session_command::SessionCommand;
mod slash;
mod steering;
mod stops;
mod terminal;
mod turn_trace;
mod upload;
mod versions;
mod workspace_read;

pub use hosted::{restrict_remote_session, restrict_to_hosted, HOSTED_SYSTEM_PROMPT, HOSTED_TOOLS};
use inbox::command_loop;
pub use link::{loop_control, EnvironmentTools, HostIdentity, HostLink, Observed};
pub use local::open_local;
use offers::{connected_line, host_offers};
use router::{list_slash_commands, router};
use services::use_server_services;

/// Events waiting for the uploader. Full means the server has stopped
/// taking them; sessions then wait rather than grow memory without bound.
const UPLOAD_QUEUE: usize = 4096;
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Commands queued for one session while it works.
const SESSION_QUEUE: usize = 64;
/// A kept session unused this long is forgotten when the host starts.
const KEPT_UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// What `sven rc` runs with.
pub struct HostOptions {
    pub config: Arc<Config>,
    /// Where every session works.
    pub working_dir: PathBuf,
    pub login: RemoteLogin,
    /// Where sessions are kept between turns and across restarts.
    pub sessions: SessionStore,
    /// A server's hosted host: attaches as the `hosted` environment, not as
    /// a directory of a person's machine.
    pub hosted: bool,
    /// The person chose to let the server's sessions reach beyond the
    /// working directory and the public internet (`sven rc --wide-access`):
    /// otherwise [`restrict_remote_session`] applies.
    pub wide_access: bool,
    /// The working directory serves several conversations (a hosted host in
    /// a sandbox, one per person): each then works in a directory of its own
    /// below it, held there, and removed with it. A container serves one
    /// conversation and a person's computer is theirs: neither is split.
    pub shared_workdir: bool,
    /// Which files a session may share with its conversation.
    pub share_reach: ShareReach,
    /// The server may open shells in the working directory (`sven rc`
    /// offers them unless `--no-terminal`; a hosted host never does).
    pub terminal: bool,
    /// The server may reach web servers on this machine's loopback (`sven rc
    /// --preview`; a hosted host never offers it).
    pub preview: bool,
    /// Report this machine's load to the server while attached (capability
    /// `usage-report`). Off for a server's own hosts - hosted, or started
    /// from a `--login-file` in a container - whose runner reports it.
    pub report_usage: bool,
    /// What this host is to the server
    /// ([`ClientKind::of`](sven_control::presence::ClientKind::of)): a person's
    /// computer, a server's environment, or a server's hosted host. A
    /// person's computer says its interactive clients report presence.
    pub client: sven_control::presence::ClientKind,
    /// Takes the link local fronts supervise the host through ([`HostLink`]).
    pub link: Option<tokio::sync::oneshot::Sender<HostLink>>,
}

/// Runs until interrupted, or until the server stops accepting the token.
///
/// # Errors
///
/// The token is refused, at start or later.
pub async fn run_host(options: HostOptions) -> anyhow::Result<()> {
    // The sign-in key is in this process's memory; its tool children are not
    // to read it from there.
    crate::sandbox::keep_memory_private()?;
    // One host serves one directory: its sessions' commands start there and
    // their relative paths resolve there, wherever this process started.
    std::env::set_current_dir(&options.working_dir)
        .map_err(|e| anyhow::anyhow!("cannot work in {}: {e}", options.working_dir.display()))?;
    let mut client = RemoteClient::new(&options.login.control_url, &options.login.token)?;
    let who = client.whoami().await?;
    // This run, which the environment is held for and the uploads are
    // numbered in.
    let run = Uuid::new_v4();
    let path = if options.hosted {
        sven_control::remote::HOSTED_ENVIRONMENT.to_string()
    } else {
        options.working_dir.display().to_string()
    };
    let offers = host_offers(&options);
    client.attach_environment(&path, run, offers).await?;
    // What nobody used for a month goes, beside the start (RSP-13); the first
    // command waits for it, so no session opens a record being removed.
    let pruning = {
        let sessions = options.sessions.clone();
        tokio::task::spawn_blocking(move || sessions.prune(KEPT_UNUSED))
    };
    crate::console::say!(
        "{}",
        connected_line(
            options.hosted,
            &options.login.server,
            &who.workspace_name,
            &who.account,
            &options.working_dir
        )
    );

    // The load of a person's own computer, for the conversation's panel.
    let usage = options
        .report_usage
        .then(|| crate::usage::start(Arc::new(client.clone()), &options.working_dir))
        .flatten();

    // Every command and event passes the fronts' taps on its way.
    // What sven's own process tree uses: its own processes only, nothing
    // of the machine's or the host's, so a hosted host reports it too.
    let mut sampler = crate::process_tree::Sampler::new();
    let telemetry = upload::Telemetry {
        client: options.client,
        process: Some(Box::new(move || sampler.sample())),
    };
    // The conversations' journals, numbered here and kept with the server.
    let journals = Arc::new(journals::Journals::new(
        options.sessions.journal_root(),
        client.clone(),
        run,
    ));
    let (taps, routed_rx) = link::wire(
        &options.login,
        &who,
        &client,
        &options.working_dir,
        telemetry,
        Some(Arc::clone(&journals)),
        options.sessions.journal_root(),
    );
    let uploads = taps.uploads.clone();
    // Permission requests travel with the sessions' events, in order.
    let (asks, mut asks_rx) = mpsc::channel::<ControlEvent>(SESSION_QUEUE);
    let ask_uploads = uploads.clone();
    tokio::spawn(async move {
        while let Some(ask) = asks_rx.recv().await {
            if ask_uploads
                .send(Upload::Event(Box::new(ask)))
                .await
                .is_err()
            {
                break;
            }
        }
    });
    // Searches go to this server, which runs and bills them.
    let mut config = (*options.config).clone();
    if !options.hosted && !options.wide_access {
        restrict_remote_session(&mut config);
    }
    use_server_services(&mut config, &options.login);
    let served_reuse = Duration::from_secs(config.skills.served_reuse_secs);
    let context = Arc::new(SessionContext {
        catalog: Default::default(),
        config: Arc::new(config),
        working_dir: options.working_dir,
        hosted: options.hosted,
        shared_workdir: options.shared_workdir,
        share_reach: options.share_reach,
        openai_base_url: options.login.openai_base_url,
        token: options.login.token,
        client: client.clone(),
        uploads: uploads.clone(),
        sessions: options.sessions,
        asks,
        mcp_tools_wait_ms: sven_frontend::MCP_TOOLS_WAIT_MS,
        environment: Arc::clone(&taps.environment),
        questions: Arc::default(),
        terminals: Arc::new(terminal::Terminals::new(offers.terminal)),
        previews: Arc::new(preview::Previews::new(offers.preview)),
        subagent_slots: Arc::default(),
        document_budget: Arc::default(),
        memory_stores: Default::default(),
        served_skills: sven_bootstrap::connectors::served_skills(served_reuse),
        journals,
        loop_revisions: Arc::clone(&taps.loop_revisions),
    });

    // What a session here can run, so the server can offer it as it is typed:
    // read from the disk on a worker, and sent when it is read.
    let listing = Arc::clone(&context);
    tokio::task::spawn_blocking(move || list_slash_commands(&listing));

    match pruning.await {
        Ok(0) => {}
        Ok(pruned) => tracing::info!("forgot {pruned} session(s) unused for 30 days"),
        Err(e) => tracing::warn!("the prune of unused sessions stopped: {e}"),
    }
    tokio::spawn(router(routed_rx, Arc::clone(&context)));
    taps.hand_to(options.link);
    crate::console::say!("{WAITING_LINE} To write to one, run `sven rc attach <id>`.");

    let result = tokio::select! {
        result = command_loop(&client, &taps.inbound, &uploads) => result,
        () = taps.stopped() => {
            crate::console::say!("Stopping. Sessions in progress end here.");
            // No report goes out once the environment is let go.
            drop(usage);
            if let Err(e) = client.detach_environment().await {
                tracing::warn!("could not tell the server this host stopped: {e:#}");
            }
            Ok(())
        }
    };
    // No shell outlives the host.
    context.terminals.shutdown();
    result
}

/// What lists the skills the connected server serves a session, as
/// (command, description). Skills of any other origin are left out: a
/// repository ships its own under any command.
type SkillList = Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

/// One session: its controller, created on the first input, and what it
/// needs to create one.
struct SessionActor {
    id: Uuid,
    context: Arc<SessionContext>,
    model: Option<String>,
    /// The language tag the server named for this conversation's replies.
    reply_language: Option<String>,
    /// The OCR model the person prefers, as the server says it with each
    /// input; shared with the session's `document_convert`.
    ocr_model: sven_tool_api::preference::PreferredModel,
    /// The tools of the apps the person has named in their messages, which
    /// the session's tool list offers in full; shared with its registry.
    mentioned: sven_tool_api::mentions::MentionedTools,
    /// The apps named in the input being taken, until that turn's message
    /// is told of them ([`Self::note_mentions`]).
    mention_named: Vec<sven_control::MentionedConnector>,
    /// The served skills as (command, description), once its controller
    /// is open.
    skills: Option<SkillList>,
    /// The session's background commands: they outlive a rebuild of its
    /// controller, and end with the session (this actor dropped).
    jobs: Arc<sven_tool_api::jobs::JobTable>,
    /// Hears each of them end.
    job_ends: mpsc::UnboundedReceiver<sven_tool_api::jobs::JobEnded>,
    history: Vec<Message>,
    /// The request whose answer the host was stopped in the middle of, kept
    /// from before a restart; asked again, it continues that answer.
    unfinished: Option<String>,
    /// The session's standing goal as it last stood, kept beside the
    /// conversation so a restarted host gives it back to the session.
    goal: Option<Goal>,
    controller: Option<SessionController>,
    /// The session being opened on a worker task, started when the host
    /// learned of the conversation ([`early_opening`]); taken, by whoever
    /// first needs the session, into `controller`.
    opening: Option<early_opening::EarlyOpening>,
    /// The conversation's journal, opened with its first controller and
    /// kept for the actor's life: every controller it opens records there.
    journal: Option<sven_journal::Journal>,
    /// The conversation's loop: its revision and run (`loops.rs`).
    loops: loops::LoopHost,
    /// A turn or a compaction is running: the last state told to the server
    /// was `Running`.
    working: bool,
    /// Numbers each uploaded event of an answer with its reply and offset
    /// (`stream-identity`, ADR 0011).
    parts: std::sync::Mutex<sven_interaction::PartTracker>,
    /// Closed: nothing is kept for it any more, even by an answer that was
    /// still finishing.
    closed: bool,
    /// Released by the router: its record is saved and the actor ends.
    released: bool,
    /// What the router reads to decide when to release it.
    activity: Arc<router::Activity>,
    /// This session's tool calls waiting for the server's permission.
    approvals: PendingApprovals,
    /// The turn running: its answer, and whether it asks about every call.
    turn: TurnAuthority,
    /// Whether the input being handled asks about every call: someone other
    /// than the conversation's owner sent it.
    asking_every_tool: bool,
    /// Each running tool call's description and when it started, to tell
    /// the server how long it ran.
    running: HashMap<String, (Instant, describe::Described)>,
    /// The answers waiting for the session's ending (`answers.rs`).
    answers: Answers,
    /// Notices that arrived while a turn ran, told when it ends
    /// (`commands.rs`).
    held_notices: std::collections::VecDeque<(sven_vocab::Notice, NoticeTurn)>,
    work_log: activity::Activity,
    /// The answer of the input being handled, and whether the session was
    /// asked to end it (else the host ends it itself).
    asking: Option<String>,
    expecting: bool,
    /// Whether the input being handled steers the running turn.
    steering_input: bool,
    /// Messages sent to steer the running turn that it has not taken yet,
    /// oldest first: a `Steered` takes them all; the turn's end leaves them
    /// to be answered next.
    steering: std::collections::VecDeque<steering::Steer>,
    /// Messages sent while a turn ran, each answered in order once the
    /// turn before it ends ([`Self::answer_queued`]).
    queued: std::collections::VecDeque<steering::Steer>,
    /// Since when the agent has been at rest while a turn is still taken as
    /// running: its ending never reached the host. Past [`answers::HOLD_LIMIT`]
    /// the host ends the turn itself ([`Self::end_unheard`]).
    rest_since: Option<Instant>,
    /// The model a test scripts in place of the server's.
    #[cfg(test)]
    scripted_model: Option<sven_model_drivers::ModelConfig>,
    events_tx: mpsc::Sender<AgentEvent>,
    events_rx: mpsc::Receiver<AgentEvent>,
    /// The session's trace: shared with its controller, so the model
    /// requests and sub-agents of a turn are stages of the turn's trace.
    trace: sven_turn::trace::TurnTrace,
    /// The running turn's stage, open from [`Self::start_turn`] to its end.
    turn_span: Option<sven_turn::trace::StageSpan>,
    /// Whether the uploader holds the running turn's context: only a turn
    /// that came with one is told to it, so an untraced host says nothing.
    trace_uploaded: bool,
    /// The trace context the server sent with each input not yet turned into
    /// a turn, by its answer; at most [`MAX_ANSWER_TRACES`], oldest dropped.
    answer_traces: std::collections::VecDeque<(String, sven_vocab::TraceContext)>,
}

impl SessionActor {
    fn new(id: Uuid, context: Arc<SessionContext>, activity: Arc<router::Activity>) -> Self {
        let (events_tx, events_rx) = mpsc::channel(1024);
        let (ended_tx, job_ends) = mpsc::unbounded_channel();
        let jobs = Arc::new(sven_tool_api::jobs::JobTable::telling(
            sven_tool_api::jobs::JobEnds(Arc::new(move |ended| {
                let _ = ended_tx.send(ended);
            })),
        ));
        Self {
            id,
            loops: loops::LoopHost::new(id, Arc::clone(&context.loop_revisions)),
            context,
            model: None,
            reply_language: None,
            ocr_model: sven_tool_api::preference::PreferredModel::default(),
            mentioned: sven_tool_api::mentions::MentionedTools::default(),
            mention_named: Vec::new(),
            skills: None,
            jobs,
            job_ends,
            history: Vec::new(),
            unfinished: None,
            goal: None,
            controller: None,
            opening: None,
            journal: None,
            working: false,
            parts: std::sync::Mutex::default(),
            closed: false,
            released: false,
            activity,
            approvals: PendingApprovals::default(),
            turn: TurnAuthority::default(),
            asking_every_tool: false,
            running: HashMap::new(),
            answers: Answers::default(),
            held_notices: std::collections::VecDeque::new(),
            work_log: activity::Activity::default(),
            asking: None,
            expecting: false,
            steering_input: false,
            steering: std::collections::VecDeque::new(),
            queued: std::collections::VecDeque::new(),
            rest_since: None,
            #[cfg(test)]
            scripted_model: None,
            events_tx,
            events_rx,
            trace: sven_turn::trace::TurnTrace::default(),
            turn_span: None,
            trace_uploaded: false,
            answer_traces: std::collections::VecDeque::new(),
        }
    }

    fn short(&self) -> String {
        self.id.to_string()[..8].to_string()
    }

    async fn run(mut self, mut commands: mpsc::Receiver<SessionCommand>) {
        loop {
            let deadline = self.answers.deadline();
            let unheard = self.rest_since.map(|since| since + answers::HOLD_LIMIT);
            tokio::select! {
                command = commands.recv() => match command {
                    Some(command) => {
                        self.handle(command).await;
                        if self.released {
                            break;
                        }
                    }
                    None => break,
                },
                Some(event) = self.events_rx.recv() => self.forward(event).await,
                Some(ended) = self.job_ends.recv() => self.job_ended(ended).await,
                Some(ended) = self.loops.superseded_rx.recv() => self.loop_superseded(ended).await,
                Some(call) = self.loops.calls_rx.recv() => self.loop_call(call).await,
                Some(turn) = self.loops.turns_rx.recv() => self.loop_turn_requested(turn).await,
                () = sleep_until(deadline), if deadline.is_some() => {
                    tracing::debug!("session {}: a stopped answer never ended", self.id);
                    self.answers.give_up();
                    self.release_held().await;
                }
                () = sleep_until(unheard), if unheard.is_some() => self.end_unheard().await,
            }
        }
    }

    async fn handle(&mut self, command: SessionCommand) {
        match command {
            SessionCommand::Open {
                history,
                replace,
                reply_language,
            } => {
                // Constant for the whole conversation, so the provider's
                // cache of the prompt stays valid: the first one stands. The
                // server sends it with every `new_session`, so a restarted,
                // resumed or moved conversation gets it again.
                if self.reply_language.is_none() {
                    self.reply_language = reply_language;
                }
                if replace {
                    self.replace_conversation(sven_executors::history_messages(history))
                        .await;
                } else if self.controller.is_none() && !self.is_opening() {
                    // Idempotent: a running session, or one opening on this
                    // conversation, keeps its own.
                    // Its own record when this host ran it before (tool calls
                    // included), else the server's flat text.
                    let interrupted = self.context.sessions.take_interrupted(self.id);
                    let mut opened = opening(
                        self.context.sessions.load(self.id),
                        sven_executors::history_messages(history),
                    );
                    if let Some(interrupted) = &interrupted {
                        crate::sessions::mark_retry_safe(&mut opened.history, interrupted);
                        self.report_interrupted(interrupted).await;
                    }
                    self.history = opened.history;
                    self.unfinished = opened.unfinished;
                    self.goal = self.context.sessions.load_goal(self.id);
                }
                // RSP-13: the session opens now, not at its first message.
                self.start_opening().await;
            }
            SessionCommand::Model(model) => {
                self.model = Some(model);
                self.start_opening().await;
            }
            SessionCommand::Input(input) => {
                // The loop's next prompt says that the person wrote (STR-3).
                self.loops.person_wrote();
                if let Some(input) = self.answers.admit(input, Instant::now()) {
                    self.take(input).await;
                }
            }
            SessionCommand::Notice(notice, turn) => self.notice(notice, turn).await,
            SessionCommand::Decide { call_id, answer } => {
                if !self.approvals.decide(&call_id, answer) {
                    tracing::debug!(
                        "session {}: no call {call_id} waits for permission",
                        self.id
                    );
                }
            }
            SessionCommand::Cancel(target) => self.stop(target).await,
            SessionCommand::CancelTool(call_id) => {
                let cancelled = self
                    .controller
                    .as_ref()
                    .is_some_and(|c| c.cancel_tool(&call_id));
                let what = if cancelled {
                    "cancelled"
                } else {
                    "no such call running"
                };
                crate::console::say!(
                    "[{}]   call {}: {what}",
                    self.short(),
                    crate::printable::call_id(&call_id)
                );
                if !cancelled {
                    // The server shows it as running: it lacks the entry
                    // that says how the call ended.
                    self.journal_due().await;
                }
            }
            SessionCommand::ReportGoal => {
                let goal = self.current_goal();
                self.send(ControlEvent::Goal {
                    session_id: self.id,
                    goal: goal.map(Box::new),
                })
                .await;
            }
            SessionCommand::Release => {
                // Never while a turn runs: the router releases only an idle
                // session, and one that became busy since keeps going.
                if self.working || self.loops.active() {
                    return;
                }
                self.keep();
                self.released = true;
                self.context.journals.release(self.id);
            }
            SessionCommand::JournalAppend(facts) => self.append_facts(facts).await,
            SessionCommand::Loop(command) => self.loop_command(command).await,
            SessionCommand::ResumeLoop => self.resume_loop().await,
            SessionCommand::Close => {
                self.closed = true;
                self.drop_opening();
                self.loops.end().await;
                self.context.journals.release(self.id);
                if let Some(controller) = &self.controller {
                    controller.cancel().await;
                }
                self.context.forget_conversation(self.id);
                crate::console::say!("[{}] closed", self.short());
            }
        }
    }

    async fn answer(&mut self, text: String, attached: &[sven_vocab::ArtifactRef]) {
        self.say_sized("message", text.len());
        self.work_log.turn_started(Instant::now());
        // Every client keeps to this limit; a message over it never reaches the model.
        if !sven_vocab::message::fits_message(&text) {
            let refusal = sven_vocab::message::too_long(text.len());
            self.journal_command("message", Some(&refusal)).await;
            return self.fail(&refusal).await;
        }
        // The server asking again for the answer this host was stopped in
        // the middle of: continue it, rather than start it over.
        let input = if self.unfinished.take().as_deref() == Some(text.as_str()) {
            crate::console::say!("[{}]   continuing the interrupted answer", self.short());
            attachments::Attached {
                text: CONTINUE_INTERRUPTED.to_string(),
                ..attachments::Attached::default()
            }
        } else {
            match slash::interpret(&text, &self.context.working_dir, self.context.hosted) {
                slash::Typed::Message(text) | slash::Typed::Expanded(text) => {
                    match self.with_attachments(text, attached).await {
                        Ok(input) => input,
                        Err(e) => {
                            self.fail(&format!("{e:#}")).await;
                            return;
                        }
                    }
                }
                slash::Typed::Usage(message) => {
                    self.reply(&message).await;
                    return;
                }
                slash::Typed::Clear => {
                    self.clear();
                    self.reply("Conversation cleared.").await;
                    return;
                }
                slash::Typed::Compact => {
                    self.compact().await;
                    return;
                }
                slash::Typed::Goal(command) => {
                    self.goal_command(command).await;
                    return;
                }
                slash::Typed::ShowGoal => {
                    let text = sven_frontend::goal::describe(self.goal.as_ref());
                    self.reply(&text).await;
                    return;
                }
                slash::Typed::Report(note) => {
                    let said = slash::report(self.controller.as_ref(), note, self.working);
                    return self.reply(&said.await).await;
                }
            }
        };
        let mut input = input;
        // A session without a controller does not know its skills yet: its
        // first message is told of the apps once it is opened (`submit`).
        if self.controller.is_some() {
            self.note_mentions(&mut input.text);
        }
        self.journal_command("message", None).await;
        if self.working {
            return self.hold_for_running_turn(input).await;
        }
        self.start_turn(self.asking.clone(), self.asking_every_tool)
            .await;
        if let Err(e) = self.submit(input).await {
            self.fail(&format!("{e:#}")).await;
        }
    }

    /// Takes one input of the server's, as the answer it names.
    async fn take(&mut self, input: answers::Input) {
        if let Some(model) = &input.ocr_model {
            self.ocr_model.set(Some(model));
        }
        let prefixes: Vec<String> = input
            .mentioned_connectors
            .iter()
            .map(|c| c.tool_prefix.clone())
            .collect();
        self.mentioned
            .add(sven_bootstrap::connectors::mentioned_tool_prefixes(
                &prefixes,
            ));
        self.mention_named.clone_from(&input.mentioned_connectors);
        self.remember_trace(input.answer_id.as_deref(), input.trace);
        self.asking = input.answer_id;
        self.asking_every_tool = input.ask_every_tool;
        self.expecting = false;
        self.steering_input = input.steer;
        let text = match &input.invoke {
            None => input.text,
            Some(invocation) => {
                let typed = slash::invocation_line(
                    invocation,
                    &input.text,
                    &self.context.working_dir,
                    self.context.hosted,
                );
                let accepted = typed.is_ok();
                let outcome = match &typed {
                    Ok(_) => sven_control::catalog::InvokeOutcome::Accepted,
                    Err(outcome) => outcome.clone(),
                };
                self.send(ControlEvent::Invoked {
                    answer_id: self.asking.clone(),
                    outcome: outcome.clone(),
                })
                .await;
                if !accepted {
                    self.reply(&slash::outcome_text(&outcome)).await;
                    self.steering_input = false;
                    self.asking = None;
                    self.asking_every_tool = false;
                    return;
                }
                typed.unwrap_or_default()
            }
        };
        self.answer(text, &input.attachments).await;
        self.steering_input = false;
        self.asking = None;
        self.asking_every_tool = false;
    }

    /// The session is asked for the answer of the input being handled.
    fn expect_ending(&mut self) {
        self.answers.expect(self.asking.clone());
        self.expecting = true;
    }

    /// Answers a command the host carried out itself, ending the answer.
    async fn reply(&mut self, text: &str) {
        self.say_sized("answered by the host", text.len());
        self.end_asked(AgentEvent::TextDelta(text.to_string()))
            .await;
    }

    /// Reports a failure the session itself never saw, ending the answer.
    async fn fail(&mut self, message: &str) {
        self.say_sized("failed", message.len());
        self.end_asked(AgentEvent::Error(message.to_string())).await;
    }

    /// Ends the answer of the input being handled with `last`; the session,
    /// if it was asked for it, no longer ends it. The state goes back to idle
    /// only when no other answer is being written.
    async fn end_asked(&mut self, last: AgentEvent) {
        if std::mem::take(&mut self.expecting) {
            self.answers.withdraw();
        }
        let id = self.asking.clone();
        self.upload(last, id.clone()).await;
        self.upload(AgentEvent::TurnComplete, id).await;
        if self.answers.writing() {
            return;
        }
        self.state(SessionState::Idle).await;
    }

    async fn forward(&mut self, event: AgentEvent) {
        match &event {
            // The kernel's per-dispatch trace: for a debugger, not a reader;
            // the host reads only whether the agent came to rest.
            AgentEvent::Transition { to, .. } => {
                self.rest_since = (self.working && to == stops::AT_REST)
                    .then(|| self.rest_since.unwrap_or_else(Instant::now));
                return;
            }
            AgentEvent::ToolCallStarted(call) => {
                let line = self.work_log.call_started(
                    &call.id,
                    &call.name,
                    call.args.to_string().len(),
                    Instant::now(),
                );
                crate::console::say!("[{}]   {line}", self.short());
            }
            AgentEvent::ToolCallFinished {
                call_id,
                tool_name,
                output,
                is_error,
                ..
            } => {
                let line = self.work_log.call_finished(
                    call_id,
                    tool_name,
                    output.len(),
                    *is_error,
                    Instant::now(),
                );
                crate::console::say!("[{}]   {line}", self.short());
            }
            AgentEvent::Error(message) => {
                self.say_sized("error", message.len());
            }
            AgentEvent::GoalUpdated(update) => {
                self.say_sized("goal updated", update.note.len());
                self.keep_goal(update.goal.clone());
            }
            _ => {}
        }
        self.loops.note_turn(&event);
        let settled_call = self.note_in_flight(&event);
        let finished = matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. });
        // Kept after every finished call too, so a host stopped mid-answer
        // loses none of the work it did.
        let checkpoint = finished
            || matches!(
                event,
                AgentEvent::ToolCallFinished { .. } | AgentEvent::Notice(_)
            );
        if matches!(event, AgentEvent::Steered { .. }) {
            self.steered().await;
        }
        let stopped = matches!(event, AgentEvent::Aborted { .. });
        // What follows the last token is a stage of the turn: the final
        // events reach the server and the conversation is kept.
        let closing = finished.then(|| self.trace.open(sven_turn::trace::Stage::TurnClose));
        let described = self.describe_call(&event);
        self.upload(event, self.answers.current()).await;
        if let Some(described) = described {
            self.send(described).await;
        }
        if checkpoint {
            self.keep();
        }
        if let Some(call_id) = settled_call {
            self.context.sessions.note_call_finished(self.id, &call_id);
        }
        if finished {
            self.rest_since = None;
            crate::console::say!(
                "[{}] {}",
                self.short(),
                self.work_log.turn_ended(stopped, Instant::now())
            );
            self.answers.ended();
            if let Some(closing) = closing {
                closing.finish(sven_turn::trace::Outcome::Ok);
            }
            self.end_turn_trace(if stopped {
                sven_turn::trace::Outcome::Cancelled
            } else {
                sven_turn::trace::Outcome::Ok
            })
            .await;
            self.state(SessionState::Idle).await;
            self.loops.settle_turn(stopped);
            self.steer_left_over(stopped).await;
            self.answer_queued().await;
            self.release_held().await;
            self.tell_held_notices().await;
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_hosted_session_offers_only_tools_that_never_touch_the_machine() {
        let mut config = sven_bootstrap::Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        restrict_to_hosted(&mut config);
        assert!(
            config.tools.web.public_only,
            "web_fetch never reaches the server's network"
        );
        let (runtime, handle, ..) =
            sven_bootstrap::RuntimeBuilder::new(std::sync::Arc::new(config), "agent")
                .with_builtin_tools(sven_bootstrap::BuiltinTools::Coding)
                .build()
                .await
                .expect("runtime builds");
        let mut names = handle.tool_registry().names();
        runtime.abort();
        names.sort();
        // The document tools read documents only in confined worker
        // processes (`ocr.isolate`), never in the host.
        assert_eq!(
            names,
            [
                "document_convert",
                "document_locate",
                "skill",
                "task",
                "web_fetch",
                "web_search"
            ],
            "every hosted tool is a real one, and nothing else is offered"
        );
    }

    /// As a hosted host really runs a session: its tool set detected and its
    /// server's services added. It runs other models there, and nothing more.
    #[tokio::test]
    async fn a_hosted_session_runs_models_at_its_server() {
        let mut config = sven_bootstrap::Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        restrict_to_hosted(&mut config);
        let login = RemoteLogin {
            server: "https://sven.example".into(),
            control_url: "https://sven.example/api/control".into(),
            openai_base_url: "https://sven.example/v1".into(),
            mcp_url: None,
            mcp_token_url: None,
            transfer_origins: Vec::new(),
            token: "server_minted_key".into(),
            workspace_id: Uuid::nil(),
            workspace_name: "Hosted".into(),
            account: "a@example.com".into(),
        };
        use_server_services(&mut config, &login);
        let (runtime, handle, ..) =
            sven_bootstrap::RuntimeBuilder::new(std::sync::Arc::new(config), "agent")
                .build()
                .await
                .expect("runtime builds");
        let mut names = handle.tool_registry().names();
        runtime.abort();
        names.sort();
        assert_eq!(
            names,
            [
                "document_convert",
                "document_locate",
                "model_schema",
                "models",
                "run_model",
                "skill",
                "task",
                "web_fetch",
                "web_search"
            ]
        );
    }

    use super::hosted::session_runtime;
    use super::*;
    use sven_control::presence::ClientKind;

    fn options_of(hosted: bool, terminal: bool, preview: bool) -> HostOptions {
        HostOptions {
            config: Arc::new(sven_bootstrap::Config::default()),
            working_dir: PathBuf::from("."),
            login: RemoteLogin {
                server: "https://sven.example".into(),
                control_url: "https://sven.example/api/control".into(),
                openai_base_url: "https://sven.example/v1".into(),
                mcp_url: None,
                mcp_token_url: None,
                transfer_origins: Vec::new(),
                token: "server_minted_key".into(),
                workspace_id: Uuid::nil(),
                workspace_name: "Host".into(),
                account: "a@example.com".into(),
            },
            sessions: SessionStore::new(PathBuf::from("kept")),
            hosted,
            wide_access: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            terminal,
            preview,
            report_usage: false,
            client: if hosted {
                ClientKind::Hosted
            } else {
                ClientKind::Machine
            },
            link: None,
        }
    }

    /// 7.9.0 offered both on every hosted host; they are off there.
    #[test]
    fn a_hosted_host_offers_neither_terminal_nor_preview() {
        let offers = host_offers(&options_of(true, false, false));
        assert_eq!(
            offers,
            sven_control::HostOffers {
                without_loops: true,
                ..sven_control::HostOffers::default()
            }
        );
        let header = sven_control::host_capabilities(offers);
        assert!(
            !header.contains("terminal") && !header.contains("preview"),
            "{header}"
        );
        // Nor loops: a loop can always run commands, and it runs none.
        assert!(!header.split(',').any(|c| c == "loops"), "{header}");
    }

    /// A server shows figures or "not measured" by this capability, so it is
    /// said by a host that reports, and by no other.
    #[cfg(target_os = "linux")]
    #[test]
    fn usage_report_is_advertised_by_a_host_that_reports_and_no_other() {
        let says = |hosted: bool, report_usage: bool| {
            let mut options = options_of(hosted, false, false);
            options.report_usage = report_usage;
            sven_control::host_capabilities(host_offers(&options)).contains("usage-report")
        };
        assert!(says(false, true));
        assert!(!says(false, false), "a --login-file host does not report");
        assert!(!says(true, false), "a hosted host does not report");
    }

    /// A server stops counting a person's computer as a client it cannot
    /// see once its host says its interactive clients report presence; no
    /// server's own host says so.
    #[test]
    fn presence_is_said_by_the_host_of_a_persons_computer_and_no_other() {
        let says = |client: ClientKind| {
            let mut options = options_of(client == ClientKind::Hosted, false, false);
            options.client = client;
            sven_control::host_capabilities(host_offers(&options))
                .split(',')
                .any(|c| c == "presence")
        };
        assert!(says(ClientKind::Machine));
        assert!(!says(ClientKind::Environment));
        assert!(!says(ClientKind::Hosted));
    }

    #[test]
    fn a_host_offers_what_its_owner_asked_for() {
        let header = sven_control::host_capabilities(host_offers(&options_of(false, true, true)));
        assert!(
            header.contains("terminal") && header.contains("preview"),
            "{header}"
        );
        let terminal_only = host_offers(&options_of(false, true, false));
        assert_eq!(
            (terminal_only.terminal, terminal_only.preview),
            (true, false)
        );
    }
    use sven_control::{HistoryEntry, HistoryRole};
    use sven_model_drivers::ModelConfig;
    use sven_test_support::http::{Response, Server};
    use sven_tool_api::Permission;

    /// A host searches through the server it signed in to, with its key:
    /// the server runs the search and bills that account.
    #[test]
    fn a_signed_in_host_searches_through_its_server() {
        let mut config = sven_bootstrap::Config::default();
        config.tools.web.search.api_key = Some("brave-key".into());
        let login = RemoteLogin {
            server: "https://sven.example".into(),
            control_url: "https://sven.example/api/control".into(),
            openai_base_url: "https://sven.example/v1".into(),
            mcp_url: None,
            mcp_token_url: None,
            transfer_origins: Vec::new(),
            token: "server_minted_key".into(),
            workspace_id: Uuid::nil(),
            workspace_name: "Workspace".into(),
            account: "a@example.com".into(),
        };
        config.tools.web.search.sven = Some(login.search_endpoint());
        assert_eq!(
            config.tools.web.search_tool(None).backend,
            sven_tools_web::SearchBackend::Sven(sven_tools_web::SvenEndpoint {
                base_url: "https://sven.example/v1".into(),
                api_key: "server_minted_key".into(),
            })
        );
    }

    /// A hosted conversation's system message is the configured prompt, or
    /// sven's hosted default, and what the site's tool servers say: no
    /// project root, sandbox path, git or tool index, which are the site's
    /// internals.
    #[test]
    fn a_hosted_session_is_prompted_with_its_configured_prompt_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = Config::default();
        config.agent.system_prompt = Some("You are a helpful assistant.".into());
        let runtime = session_runtime(&config, dir.path(), true, true).unwrap();
        assert!(
            runtime.no_system,
            "the built-in prompt and its context sections are left out"
        );
        assert!(
            runtime.keep_server_guidance,
            "the model learns what the person's connected tools are for"
        );
        assert_eq!(
            runtime.system_prompt_override.as_deref(),
            Some("You are a helpful assistant.")
        );
    }

    #[test]
    fn a_hosted_session_without_a_configured_prompt_gets_one_that_names_no_path() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = session_runtime(&Config::default(), dir.path(), true, true).unwrap();
        assert!(runtime.no_system);
        let prompt = runtime
            .system_prompt_override
            .expect("a hosted session always has a prompt");
        assert!(
            !prompt.contains('/'),
            "no path in the hosted default: {prompt}"
        );
    }

    #[test]
    fn a_session_on_a_persons_computer_keeps_its_project_context() {
        let dir = std::path::Path::new("someone/project");
        let mut config = Config::default();
        config.agent.system_prompt = Some("Be terse.".into());
        let runtime = session_runtime(&config, dir, false, false).unwrap();
        assert!(
            !runtime.no_system,
            "the project context stays for a local session"
        );
        assert_eq!(runtime.project_root.as_deref(), Some(dir));
        assert_eq!(runtime.system_prompt_override.as_deref(), Some("Be terse."));
    }

    fn turn(role: HistoryRole, text: &str) -> HistoryEntry {
        HistoryEntry {
            role,
            text: text.into(),
            attachments: Vec::new(),
        }
    }

    /// A session with a live controller (mock model) holding the original
    /// turns, as after the server's first question and answer.
    async fn running_session(dir: &std::path::Path) -> SessionActor {
        let mut actor = idle_session(dir, mock_config(), 0);
        let model = ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        };
        actor.history = sven_executors::history_messages([
            turn(HistoryRole::User, "first question"),
            turn(HistoryRole::Assistant, "first answer"),
            turn(HistoryRole::User, "second question"),
            turn(HistoryRole::Assistant, "second answer"),
        ]);
        actor.controller = Some(actor.open_controller(model).await.expect("opens"));
        actor
    }

    fn mock_config() -> Config {
        let mut config = Config::default();
        config.model.provider = "mock".into();
        config.model.name = "mock-model".into();
        config
    }

    /// A session of this host not opened yet, with `config`, whose opening
    /// waits `mcp_tools_wait_ms` for its MCP servers' tools.
    #[test]
    fn its_model_calls_name_the_conversation_so_the_server_records_their_cost() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = idle_session(dir.path(), Config::default(), 0);
        actor.model = Some("e2e/agent".into());
        let model = actor.model_config().expect("a model was chosen");
        assert_eq!(model.session, Some(actor.id.to_string()));
    }

    fn idle_session(dir: &std::path::Path, config: Config, mcp_tools_wait_ms: u64) -> SessionActor {
        let (actor, kept_open) = uploading_session(dir, config, mcp_tools_wait_ms);
        std::mem::forget(kept_open);
        actor
    }

    /// [`idle_session`], with what the session uploads left to be read.
    fn uploading_session(
        dir: &std::path::Path,
        config: Config,
        mcp_tools_wait_ms: u64,
    ) -> (SessionActor, mpsc::Receiver<Upload>) {
        let (uploads, uploaded) = mpsc::channel(256);
        let (asks, _asks_open) = mpsc::channel(8);
        std::mem::forget(_asks_open);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(config),
            working_dir: dir.to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.join("kept")),
            asks,
            mcp_tools_wait_ms,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        (
            SessionActor::new(Uuid::new_v4(), context, Arc::default()),
            uploaded,
        )
    }

    /// An MCP server over Streamable HTTP with one tool, `ping`, that lists
    /// it only after `delay`, as the connectors server does while it reads
    /// each connected account's tools from its service. The server, and the
    /// URL of its MCP endpoint.
    fn slow_mcp_server(delay: std::time::Duration) -> (Server, String) {
        mcp_server_with_tools(&["ping"], delay)
    }

    /// [`slow_mcp_server`] with the tools `names` instead of `ping`.
    fn mcp_server_with_tools(names: &[&str], delay: std::time::Duration) -> (Server, String) {
        let tools: Vec<serde_json::Value> = names
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "description": "Answers pong.",
                    "inputSchema": { "type": "object" },
                })
            })
            .collect();
        let server = Server::start(move |http| {
            let request: serde_json::Value = serde_json::from_slice(&http.body).unwrap_or_default();
            let result = match request["method"].as_str() {
                Some("initialize") => Some(serde_json::json!({
                    "protocolVersion": request["params"]["protocolVersion"],
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "slow", "version": "1" },
                })),
                Some("tools/list") => {
                    std::thread::sleep(delay);
                    Some(serde_json::json!({ "tools": tools }))
                }
                _ => None,
            };
            // A request it does not serve (a newer protocol's discovery,
            // say) is answered as unknown, as a server of the 2025-11-25
            // protocol does.
            let answer = |id, outcome: (&str, serde_json::Value)| {
                let mut body = serde_json::json!({ "jsonrpc": "2.0", "id": id });
                body[outcome.0] = outcome.1;
                Response::json(200, body)
            };
            match (http.method == "POST", request.get("id").cloned(), result) {
                (true, Some(id), Some(result)) => answer(id, ("result", result)),
                (true, Some(id), None) => answer(
                    id,
                    (
                        "error",
                        serde_json::json!({ "code": -32601, "message": "method not found" }),
                    ),
                ),
                (true, None, _) => Response::new(202),
                (false, _, _) => Response::new(405),
            }
        });
        let url = format!("{}/mcp", server.url());
        (server, url)
    }

    /// A hosted session's configuration, without the confinement, signed in
    /// to a server whose connectors are at `url`: the connectors server is
    /// its one MCP server, and tools are disclosed on demand.
    fn connectors_config(url: &str) -> Config {
        let mut config = mock_config();
        config.tools.disclosure.mode = sven_bootstrap::Disclosure::Deferred;
        crate::restrict_to_hosted(&mut config);
        let login = RemoteLogin {
            server: "http://127.0.0.1".into(),
            control_url: "http://127.0.0.1/api/workspace".into(),
            openai_base_url: "http://127.0.0.1/v1".into(),
            mcp_url: Some(url.into()),
            mcp_token_url: None,
            transfer_origins: Vec::new(),
            token: "host_key".into(),
            workspace_id: Uuid::nil(),
            workspace_name: "Hosted".into(),
            account: "a@example.com".into(),
        };
        use_server_services(&mut config, &login);
        config
    }

    /// [`connectors_config`] with the tools listed in full: the session waits
    /// for its servers before its first turn (SL-SPEC-012 RSP-12).
    fn listed_in_full(url: &str) -> Config {
        let mut config = connectors_config(url);
        config.tools.disclosure.mode = sven_bootstrap::Disclosure::Full;
        config
    }

    fn mock_model() -> ModelConfig {
        ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        }
    }

    const PING: &str = "connectors-ping";

    /// The person asks right away, while the connectors server still reads
    /// their accounts' tools: a session that lists its tools in full waits,
    /// so the session that answers already has them.
    #[tokio::test]
    async fn a_session_opens_with_the_tools_of_a_server_still_listing_them() {
        let dir = tempfile::tempdir().unwrap();
        let (_server, url) = slow_mcp_server(std::time::Duration::from_secs(2));
        let mut actor = idle_session(dir.path(), listed_in_full(&url), 15_000);
        let controller = actor.open_controller(mock_model()).await.expect("opens");
        let registry = controller.tool_registry();
        assert!(
            registry.get(PING).is_some(),
            "the session opened without the server's tools: {:?}",
            registry.names()
        );
        // Listed in full, the session has no discovery tool: every tool is
        // in its list.
        assert!(registry.get(sven_bootstrap::DISCOVERY_TOOL).is_none());
    }

    /// A hosted session whose server serves the tools `served` after
    /// `connectors`, opened without waiting for the server (its tools are
    /// disclosed on request): the tools its first request offers and the text
    /// of its system prompt.
    async fn hosted_session_serving(served: &[&str]) -> (Vec<String>, String) {
        let dir = tempfile::tempdir().unwrap();
        let mut names: Vec<String> = (0..200).map(|n| format!("account_tool_{n}")).collect();
        names.extend(served.iter().map(|name| (*name).to_string()));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let (_server, url) = mcp_server_with_tools(&names, std::time::Duration::ZERO);
        let mut actor = idle_session(dir.path(), connectors_config(&url), 15_000);
        Arc::get_mut(&mut actor.context)
            .expect("the actor's context")
            .hosted = true;
        let controller = actor.open_controller(mock_model()).await.expect("opens");
        let offered = controller
            .tool_registry()
            .schemas_offered(&[], "agent", &[])
            .into_iter()
            .map(|schema| schema.name)
            .collect();
        let prompt = controller
            .history()
            .iter()
            .filter(|m| m.role == sven_model::Role::System)
            .filter_map(|m| m.as_text().map(str::to_string))
            .collect::<Vec<_>>()
            .join("\n");
        (offered, prompt)
    }

    /// With the offer off the server does not serve the tools: nothing in the
    /// prompt or the request names them, so the model is never told to call
    /// a tool it does not have.
    #[tokio::test]
    async fn a_hosted_session_without_the_move_tools_hears_nothing_of_them() {
        let (offered, prompt) = hosted_session_serving(&[]).await;
        assert!(!prompt.contains("sven_suggest_move"), "{prompt}");
        assert!(!prompt.contains("sven_places"), "{prompt}");
        assert!(
            !offered.iter().any(|name| name.contains("sven_")),
            "{offered:?}"
        );
    }

    /// A server slower than the session's wait still reaches it, once it has
    /// listed its tools.
    #[tokio::test]
    async fn a_server_that_lists_its_tools_after_the_session_opened_reaches_it() {
        let dir = tempfile::tempdir().unwrap();
        let (_server, url) = slow_mcp_server(std::time::Duration::from_secs(1));
        let mut actor = idle_session(dir.path(), connectors_config(&url), 0);
        let controller = actor.open_controller(mock_model()).await.expect("opens");
        let registry = controller.tool_registry();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
        while registry.get(PING).is_none() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(
            registry.get(PING).is_some(),
            "the server's tools never reached the session: {:?}",
            registry.names()
        );
    }

    /// A repository can ship a skill under any command, an app's prefix
    /// included: only the skills the connected server serves are described to
    /// the agent as the app's, never the project's own. The first message of
    /// a session names an app before the session has a controller, so before
    /// its skills are known: the note is written once they are.
    #[tokio::test]
    async fn a_project_skill_with_an_apps_prefix_is_not_named_as_the_apps() {
        let dir = tempfile::tempdir().unwrap();
        let skill = dir.path().join(".sven/skills/notes_main__guide");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: notes_main__guide\ndescription: \"How to file a note\"\n---\n\nBody.\n",
        )
        .unwrap();
        let mut actor = idle_session(dir.path(), mock_config(), 0);
        actor.scripted_model = Some(ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        });
        actor
            .take(answers::Input {
                text: "file this".into(),
                answer_id: Some("a".into()),
                attachments: Vec::new(),
                steer: false,
                ask_every_tool: false,
                ocr_model: None,
                mentioned_connectors: vec![sven_control::MentionedConnector {
                    name: "Notes".into(),
                    account: "main".into(),
                    tool_prefix: "notes_main__".into(),
                }],
                trace: None,
                invoke: None,
            })
            .await;
        let controller = actor.controller.as_ref().expect("the session opened");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let said = loop {
            let said = texts(&controller.history()).join("\n");
            if said.contains("[sven:mentioned]") || tokio::time::Instant::now() > deadline {
                break said;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        assert!(said.contains("Notes (main)"), "{said}");
        assert!(!said.contains("How to file a note"), "{said}");
    }

    fn texts(history: &[Message]) -> Vec<String> {
        history
            .iter()
            .filter(|m| m.role != sven_model::Role::System)
            .map(|m| m.as_text().unwrap_or_default().to_string())
            .collect()
    }

    #[tokio::test]
    async fn replacing_history_leaves_a_running_session_with_exactly_the_given_turns() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = running_session(dir.path()).await;
        assert_eq!(
            texts(&actor.controller.as_ref().unwrap().history()).len(),
            4,
            "the session starts with the original turns"
        );

        // Regenerate the second answer: the server sends the turns before
        // the question, then the question again as input.
        let replacement = vec![
            turn(HistoryRole::User, "first question"),
            turn(HistoryRole::Assistant, "first answer"),
        ];
        actor
            .handle(SessionCommand::Open {
                history: replacement,
                replace: true,
                reply_language: None,
            })
            .await;

        assert!(actor.controller.is_none(), "the old session is let go");
        assert_eq!(texts(&actor.history), ["first question", "first answer"]);
        let kept = actor.context.sessions.load(actor.id).expect("kept copy");
        assert_eq!(
            texts(&kept),
            ["first question", "first answer"],
            "a restart does not bring the taken-back turns back"
        );

        // The next session opens on exactly that history: the question
        // arrives once, as the input.
        let model = actor.model_config().unwrap_or(ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        });
        let reopened = actor.open_controller(model).await.expect("opens");
        assert_eq!(
            texts(&reopened.history()),
            ["first question", "first answer"]
        );
    }

    /// A conversation moves back to a place that kept its record from the
    /// last visit and is not running it now: the record is replaced by the
    /// server's history, on disk and for the next opening.
    #[tokio::test]
    async fn replacing_history_replaces_the_kept_record_of_a_session_that_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = idle_session(dir.path(), mock_config(), 0);
        let old = sven_executors::history_messages([
            turn(HistoryRole::User, "old question"),
            turn(HistoryRole::Assistant, "old answer"),
        ]);
        actor.context.sessions.save(actor.id, &old).unwrap();
        assert!(actor.controller.is_none(), "nothing runs this session");

        actor
            .handle(SessionCommand::Open {
                history: vec![
                    turn(HistoryRole::User, "moved question"),
                    turn(HistoryRole::Assistant, "moved answer"),
                ],
                replace: true,
                reply_language: None,
            })
            .await;

        let kept = actor.context.sessions.load(actor.id).expect("kept copy");
        assert_eq!(texts(&kept), ["moved question", "moved answer"]);
        assert_eq!(texts(&actor.history), ["moved question", "moved answer"]);
    }

    /// The conversation's goal belongs to the place that heard it: when the
    /// server replaces the history (a move), the goal kept for the session
    /// is dropped, so the next opening does not bring it back.
    #[tokio::test]
    async fn replacing_history_drops_the_goal_the_place_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = idle_session(dir.path(), mock_config(), 0);
        let kept = Goal::new("goal-1".into(), "port the parser".into(), Some(20), None);
        actor
            .context
            .sessions
            .save_goal(actor.id, Some(&kept))
            .unwrap();
        actor.goal = Some(kept);

        actor
            .handle(SessionCommand::Open {
                history: vec![turn(HistoryRole::User, "moved question")],
                replace: true,
                reply_language: None,
            })
            .await;

        assert!(actor.context.sessions.load_goal(actor.id).is_none());
        assert!(actor.current_goal().is_none());
        let model = ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        };
        let reopened = actor.open_controller(model).await.expect("opens");
        assert!(reopened.current_goal().is_none());
    }

    /// The reply language of a conversation is the first the server names and
    /// then stays, whatever a later `new_session` (sent before every input)
    /// says, so the prompt never changes under the provider's cache.
    #[tokio::test]
    async fn the_reply_language_is_the_first_one_named_and_stays() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = idle_session(dir.path(), mock_config(), 0);
        for tag in [None, Some("sv"), Some("de"), None] {
            actor
                .handle(SessionCommand::Open {
                    history: Vec::new(),
                    replace: false,
                    reply_language: tag.map(str::to_string),
                })
                .await;
        }
        assert_eq!(actor.reply_language.as_deref(), Some("sv"));
    }

    #[tokio::test]
    async fn opening_again_without_replace_keeps_the_running_conversation() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = running_session(dir.path()).await;
        actor
            .handle(SessionCommand::Open {
                history: vec![turn(HistoryRole::User, "other")],
                replace: false,
                reply_language: None,
            })
            .await;
        assert_eq!(
            texts(&actor.controller.as_ref().unwrap().history()).len(),
            4
        );
    }

    /// Spec: the server's `notify` is told to the conversation as a notice, not
    /// as the person's message. It starts no turn unless asked; one that
    /// arrives while a turn runs is held until the turn ends; the turn it
    /// starts is the answer the server named, which its tool requests carry;
    /// and the kept conversation holds it as the host's.
    #[tokio::test]
    async fn a_notice_is_told_as_a_notice_and_starts_a_turn_only_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = running_session(dir.path()).await;
        let notice = sven_vocab::Notice::new("job.finished", "The render is ready.").unwrap();

        actor.notice(notice.clone(), NoticeTurn::Later).await;
        assert!(!actor.working, "no turn was asked for");
        loop {
            let event = tokio::time::timeout(Duration::from_secs(15), actor.events_rx.recv())
                .await
                .expect("the notice is announced")
                .expect("the session is alive");
            let announced = matches!(&event, AgentEvent::Notice(n) if *n == notice);
            assert!(
                !matches!(event, AgentEvent::TurnComplete),
                "no turn was asked for"
            );
            actor.forward(event).await;
            if announced {
                break;
            }
        }
        let kept = actor.context.sessions.load(actor.id).expect("kept copy");
        let last = kept.last().unwrap();
        assert_eq!(last.role, sven_model::Role::User);
        assert_eq!(
            sven_vocab::Notice::parse(last.as_text().unwrap()),
            Some(notice.clone())
        );

        // Asked for a turn, the session answers it, and a notice told while
        // that turn runs waits for the turn's end.
        let answer_id = Some("wake-answer".to_string());
        actor
            .notice(
                notice.clone(),
                NoticeTurn::Now {
                    answer_id: answer_id.clone(),
                },
            )
            .await;
        assert!(actor.working);
        assert_eq!(
            actor.turn.get().answer_id,
            answer_id,
            "the turn is the named answer"
        );
        actor.notice(notice.clone(), NoticeTurn::Later).await;
        assert_eq!(actor.held_notices.len(), 1);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let event = tokio::time::timeout_at(deadline, actor.events_rx.recv())
                .await
                .expect("the turn ends in time")
                .expect("the session is alive");
            let over = matches!(event, AgentEvent::TurnComplete);
            actor.forward(event).await;
            if over {
                break;
            }
        }
        assert!(!actor.working);
        assert!(actor.held_notices.is_empty(), "the held notice was told");
    }

    /// Spec: an input that arrives with a trace context makes its turn a stage
    /// of that trace, and the events the session uploads while it runs carry
    /// the turn's context; they carry none once it ends. An input without one
    /// (or with a context that is not valid) is served as before, uploading
    /// no trace.
    #[tokio::test]
    async fn a_turn_runs_under_the_trace_its_input_came_with_and_uploads_it() {
        use sven_turn::trace::Stage;
        let dir = tempfile::tempdir().unwrap();
        let (mut actor, mut uploaded) = uploading_session(dir.path(), mock_config(), 0);
        actor.scripted_model = Some(ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        });
        let caller = sven_vocab::TraceContext::parse(
            "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            None,
        )
        .unwrap();
        let input = |answer: &str, trace| answers::Input {
            text: "hello".into(),
            answer_id: Some(answer.into()),
            attachments: Vec::new(),
            steer: false,
            ask_every_tool: false,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            trace,
            invoke: None,
        };
        async fn finish(actor: &mut SessionActor) {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
            loop {
                let event = tokio::time::timeout_at(deadline, actor.events_rx.recv())
                    .await
                    .expect("the turn ends in time")
                    .expect("the session is alive");
                let over = matches!(event, AgentEvent::TurnComplete);
                actor.forward(event).await;
                if over {
                    break;
                }
            }
        }

        actor.take(input("traced", Some(caller.clone()))).await;
        finish(&mut actor).await;
        actor.take(input("plain", None)).await;
        finish(&mut actor).await;

        let mut traces = Vec::new();
        while let Ok(upload) = uploaded.try_recv() {
            if let Upload::Trace { context, .. } = upload {
                traces.push(context);
            }
        }
        // Set when the traced turn began, cleared when it ended; the plain
        // turn says nothing.
        assert_eq!(traces.len(), 2, "{traces:?}");
        let turn_context = traces[0]
            .as_ref()
            .expect("the traced turn uploads its trace");
        assert_eq!(turn_context.trace_id(), caller.trace_id());
        assert_ne!(turn_context.span_id(), caller.span_id());
        assert!(traces[1].is_none());

        let records = actor.trace.records();
        let turns: Vec<_> = records.iter().filter(|r| r.stage == Stage::Turn).collect();
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].trace_id, caller.trace_id());
        assert_eq!(
            turns[0].parent_span_id.as_deref(),
            Some(caller.span_id().as_str())
        );
        assert_eq!(turns[0].span_id, turn_context.span_id());
        assert_eq!(turns[1].parent_span_id, None);
    }

    /// A goal set at rest starts a turn as the answer of the `/goal` input:
    /// a tool call of that turn asks for permission as that answer, never as
    /// the one before it, which the server has ended and would neither show
    /// nor approve, so the call would wait for an answer that never comes.
    #[tokio::test]
    async fn a_goal_started_at_rest_asks_for_permission_as_its_own_answer() {
        let dir = tempfile::tempdir().unwrap();
        let mut actor = running_session(dir.path()).await;
        // The answer before, already ended.
        actor.start_turn(Some("before".into()), false).await;
        actor.asking = Some("goal".into());
        actor.answer("/goal tidy the readme".into(), &[]).await;
        assert!(actor.working, "the goal's answer is running");
        assert_eq!(
            actor.turn.get(),
            crate::approvals::Turn {
                answer_id: Some("goal".into()),
                ask_every_tool: false,
            }
        );
    }

    /// A goal is one answer to the server: its turns follow each other with
    /// no end in between, the answer ends when the goal stops, and the goal
    /// is kept, so a host started again on the same directory has it back.
    #[tokio::test]
    async fn a_goal_runs_as_one_answer_and_a_restarted_host_has_it_back() {
        use sven_vocab::goal::GoalStatus;
        let dir = tempfile::tempdir().unwrap();
        let mut actor = running_session(dir.path()).await;
        actor.answer("/goal tidy the readme".into(), &[]).await;
        assert!(actor.working, "the answer is running");

        let mut ended = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        while ended == 0 {
            let event = tokio::time::timeout_at(deadline, actor.events_rx.recv())
                .await
                .expect("the goal ends in time")
                .expect("the session is alive");
            if matches!(event, AgentEvent::TurnComplete) {
                ended += 1;
            }
            actor.forward(event).await;
        }
        assert!(!actor.working, "the answer ended with the goal");
        // The mock model answers without ever acting: the goal took its turns
        // in that one answer and was blocked by the supervisor.
        let kept = actor
            .context
            .sessions
            .load_goal(actor.id)
            .expect("the goal is kept");
        assert_eq!(kept.status, GoalStatus::Blocked);
        assert_eq!(kept.turns_used, 3);

        let mut again = SessionActor::new(actor.id, Arc::clone(&actor.context), Arc::default());
        again
            .handle(SessionCommand::Open {
                history: Vec::new(),
                replace: false,
                reply_language: None,
            })
            .await;
        assert_eq!(again.goal.map(|g| g.status), Some(GoalStatus::Blocked));
    }

    /// A turn that started a background command ends: the session is still
    /// in use while the command runs, so the host keeps watching it however
    /// long nobody writes; once the last one ends it is idle again.
    #[tokio::test]
    async fn a_session_is_in_use_while_its_background_jobs_run() {
        let dir = tempfile::tempdir().unwrap();
        let (uploads, _sent) = mpsc::channel(64);
        let (asks, _asks_open) = mpsc::channel(8);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(mock_config()),
            working_dir: dir.path().to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.path().join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.path().join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        let activity = Arc::new(router::Activity::default());
        let mut actor = SessionActor::new(Uuid::new_v4(), context, Arc::clone(&activity));
        let (finish, finished) = tokio::sync::oneshot::channel::<()>();
        actor.state(SessionState::Running).await;
        actor
            .jobs
            .start("npm run dev".into(), "buf_0001".into(), async move {
                let _ = finished.await;
                sven_tool_api::jobs::JobExit {
                    described: "exit 0".into(),
                    failed: false,
                    elapsed: Duration::from_secs(900),
                }
            });
        actor.state(SessionState::Idle).await;
        assert!(
            activity.idle_for(Instant::now()).is_none(),
            "a session whose job runs is in use"
        );
        finish.send(()).unwrap();
        let ended = actor.job_ends.recv().await.expect("the job's end is heard");
        actor.job_ended(ended).await;
        assert!(
            activity.idle_for(Instant::now()).is_some(),
            "with its last job ended it is idle"
        );
    }

    /// A background command of the session ends: the server is told, with
    /// what the agent should hear, so it can start a turn on it.
    #[tokio::test]
    async fn a_background_job_that_ends_is_told_to_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let (uploads, mut sent) = mpsc::channel(64);
        let (asks, _asks_open) = mpsc::channel(8);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(mock_config()),
            working_dir: dir.path().to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.path().join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.path().join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        let mut actor = SessionActor::new(Uuid::new_v4(), context, Arc::default());
        actor
            .jobs
            .start("make release".into(), "buf_0001".into(), async {
                sven_tool_api::jobs::JobExit {
                    described: "exit 0".into(),
                    failed: false,
                    elapsed: Duration::from_secs(3),
                }
            });
        let ended = actor.job_ends.recv().await.expect("the job's end is heard");
        actor.job_ended(ended).await;
        let Some(Upload::Event(event)) = sent.recv().await else {
            panic!("an event");
        };
        match *event {
            ControlEvent::JobEnded { session_id, text } => {
                assert_eq!(session_id, actor.id);
                assert!(
                    text.contains("Background job 1 ended (exit 0, after 3s): make release"),
                    "{text}"
                );
            }
            other => panic!("expected job_ended, got {other:?}"),
        }
    }

    /// The server asks how a goal stands; a session this run has not opened
    /// answers from what it kept, without opening one.
    #[tokio::test]
    async fn a_goal_is_reported_from_what_was_kept_without_opening_the_session() {
        use sven_vocab::goal::GoalStatus;
        let dir = tempfile::tempdir().unwrap();
        let (uploads, mut sent) = mpsc::channel(64);
        let (asks, _asks_open) = mpsc::channel(8);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(mock_config()),
            working_dir: dir.path().to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.path().join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.path().join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        let id = Uuid::new_v4();
        let mut kept = Goal::new("goal-1".into(), "port the parser".into(), Some(20), None);
        kept.status = GoalStatus::Paused;
        context.sessions.save_goal(id, Some(&kept)).unwrap();

        let mut actor = SessionActor::new(id, Arc::clone(&context), Arc::default());
        actor.handle(SessionCommand::ReportGoal).await;
        assert!(actor.controller.is_none(), "nothing was opened to answer");
        let Some(Upload::Event(event)) = sent.recv().await else {
            panic!("an answer is uploaded");
        };
        match *event {
            ControlEvent::Goal { session_id, goal } => {
                assert_eq!(session_id, id);
                assert_eq!(goal.map(|g| g.status), Some(GoalStatus::Paused));
            }
            other => panic!("{other:?}"),
        }
    }

    /// The person stops a goal and at once sends the next request. The
    /// server already ended the stopped answer and shows the new one; every
    /// event the stopped turn still sends names the stopped answer, so it
    /// never ends or fills the new one, and the new request waits for the
    /// stopped turn instead of being lost to it.
    #[tokio::test]
    async fn a_stopped_answers_late_events_never_reach_the_next_answer() {
        let dir = tempfile::tempdir().unwrap();
        let (uploads, mut sent) = mpsc::channel(UPLOAD_QUEUE);
        let (asks, _asks_open) = mpsc::channel(8);
        let context = Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(mock_config()),
            working_dir: dir.path().to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url: String::new(),
            token: String::new(),
            client: crate::client::RemoteClient::new("http://127.0.0.1:9/api", "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.path().join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.path().join("kept").join("journal")),
            loop_revisions: Arc::default(),
        });
        let mut actor = SessionActor::new(Uuid::new_v4(), context, Arc::default());
        let model = ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            ..ModelConfig::default()
        };
        actor.controller = Some(actor.open_controller(model).await.expect("opens"));
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        let input = |text: &str, id: &str| {
            SessionCommand::Input(answers::Input {
                text: text.into(),
                answer_id: Some(id.into()),
                attachments: Vec::new(),
                steer: false,
                ask_every_tool: false,
                ocr_model: None,
                mentioned_connectors: Vec::new(),
                trace: None,
                invoke: None,
            })
        };
        commands
            .send(input("/goal tidy the readme", "a"))
            .await
            .unwrap();
        commands.send(SessionCommand::Cancel(None)).await.unwrap();
        commands.send(input("/goal resume", "b")).await.unwrap();

        let mut tagged = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let upload = tokio::time::timeout_at(deadline, sent.recv())
                .await
                .expect("the next answer ends in time")
                .expect("the session is alive");
            let Upload::Event(event) = upload else {
                continue;
            };
            let ControlEvent::Session {
                event, answer_id, ..
            } = *event
            else {
                continue;
            };
            let ending = matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. });
            tagged.push((answer_id.clone(), ending));
            if ending && answer_id.as_deref() == Some("b") {
                break;
            }
        }
        task.abort();

        assert!(
            tagged.iter().all(|(id, _)| id.is_some()),
            "every event names its answer: {tagged:?}"
        );
        let first_of_b = tagged
            .iter()
            .position(|(id, _)| id.as_deref() == Some("b"))
            .unwrap();
        let (before, after) = tagged.split_at(first_of_b);
        assert!(
            before
                .iter()
                .any(|(id, ending)| *ending && id.as_deref() == Some("a")),
            "the stopped answer ended before the next began: {tagged:?}"
        );
        assert!(
            after.iter().all(|(id, _)| id.as_deref() == Some("b")),
            "nothing of the stopped answer lands in the next: {tagged:?}"
        );
        assert_eq!(
            after.iter().filter(|(_, ending)| *ending).count(),
            1,
            "the next answer ends once: {tagged:?}"
        );
    }

    /// A session context on a scratch directory: its client reaches the
    /// server at `client_url`, and a model chosen for it is asked at
    /// `openai_base_url`.
    fn test_context(
        dir: &std::path::Path,
        uploads: mpsc::Sender<Upload>,
        asks: mpsc::Sender<ControlEvent>,
        client_url: &str,
        openai_base_url: String,
    ) -> Arc<SessionContext> {
        Arc::new(SessionContext {
            catalog: Default::default(),
            config: Arc::new(mock_config()),
            working_dir: dir.to_path_buf(),
            hosted: false,
            shared_workdir: false,
            share_reach: ShareReach::WorkingDirectory,
            openai_base_url,
            token: String::new(),
            client: crate::client::RemoteClient::new(client_url, "token").unwrap(),
            uploads,
            sessions: SessionStore::new(dir.join("kept")),
            asks,
            mcp_tools_wait_ms: 0,
            environment: Arc::default(),
            questions: Arc::default(),
            terminals: Arc::default(),
            previews: Arc::default(),
            subagent_slots: Arc::default(),
            document_budget: Arc::default(),
            memory_stores: Default::default(),
            served_skills: None,
            journals: super::journals::offline(dir.join("kept").join("journal")),
            loop_revisions: Arc::default(),
        })
    }

    /// A session on the scripted model of `responses`, opened, with what it
    /// uploads and the permission it asks for.
    async fn scripted_session(
        dir: &std::path::Path,
        responses: &str,
    ) -> (
        SessionActor,
        mpsc::Receiver<Upload>,
        mpsc::Receiver<ControlEvent>,
    ) {
        let script = dir.join("responses.yaml");
        std::fs::write(&script, responses).unwrap();
        let (uploads, sent) = mpsc::channel(UPLOAD_QUEUE);
        let (asks, asked) = mpsc::channel(8);
        let context = test_context(dir, uploads, asks, "http://127.0.0.1:9/api", String::new());
        let mut actor = SessionActor::new(Uuid::new_v4(), context, Arc::default());
        let model = ModelConfig {
            provider: "mock".into(),
            name: "mock-model".into(),
            mock_responses_file: Some(script.to_string_lossy().into_owned()),
            ..ModelConfig::default()
        };
        actor.model = Some(model.name.clone());
        actor.scripted_model = Some(model.clone());
        actor.controller = Some(actor.open_controller(model).await.expect("opens"));
        (actor, sent, asked)
    }

    fn typed(text: &str, id: &str, steer: bool) -> SessionCommand {
        SessionCommand::Input(answers::Input {
            text: text.into(),
            answer_id: Some(id.into()),
            attachments: Vec::new(),
            steer,
            ask_every_tool: false,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            trace: None,
            invoke: None,
        })
    }

    /// What [`events_until_ended`] shows its caller as it reads the uploads.
    enum Seen<'a> {
        /// An event of the session's.
        Event(&'a AgentEvent),
        /// The answer to a `ReportGoal`: the session has handled every
        /// command sent before it.
        Handled,
    }

    /// A shell command that runs until the test calls [`open_gate`] for
    /// `dir`: a tool certainly still running while the test sends what must
    /// reach the session meanwhile, however loaded the host. Scripts name it
    /// in YAML as `shell_command: "<this>"`.
    fn gated(dir: &std::path::Path) -> String {
        format!(
            "until [ -e '{}' ]; do sleep 0.05; done",
            dir.join("gate-open").display()
        )
    }

    /// Lets every [`gated`] call for `dir` end.
    fn open_gate(dir: &std::path::Path) {
        std::fs::write(dir.join("gate-open"), "").unwrap();
    }

    /// Sends `ReportGoal` and returns once its answer is uploaded, when the
    /// session has handled every command sent before it, with the session's
    /// events uploaded meanwhile.
    async fn handled(
        sent: &mut mpsc::Receiver<Upload>,
        commands: &mpsc::Sender<SessionCommand>,
    ) -> Vec<(Option<String>, AgentEvent)> {
        commands.send(SessionCommand::ReportGoal).await.unwrap();
        let mut seen = Vec::new();
        loop {
            let upload = tokio::time::timeout(Duration::from_secs(60), sent.recv())
                .await
                .expect("the session answers")
                .expect("the session is alive");
            let Upload::Event(event) = upload else {
                continue;
            };
            match *event {
                ControlEvent::Goal { .. } => return seen,
                ControlEvent::Session {
                    event, answer_id, ..
                } => seen.push((answer_id, event)),
                _ => {}
            }
        }
    }

    /// The session's events as (answer, event), until `last` ends; each
    /// permission asked for is given.
    async fn events_until_ended(
        sent: &mut mpsc::Receiver<Upload>,
        asked: &mut mpsc::Receiver<ControlEvent>,
        commands: &mpsc::Sender<SessionCommand>,
        mut on_event: impl FnMut(Seen<'_>) -> Option<SessionCommand>,
        last: &str,
    ) -> Vec<(Option<String>, AgentEvent)> {
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let upload = tokio::select! {
                upload = sent.recv() => upload.expect("the session is alive"),
                Some(ask) = asked.recv() => {
                    if let ControlEvent::ToolNeedsApproval { call_id, .. } = ask {
                        commands.send(SessionCommand::Decide { call_id, answer: Permission::Allowed }).await.unwrap();
                    }
                    continue;
                }
                () = tokio::time::sleep_until(deadline) => panic!("{last} did not end in time: {seen:?}"),
            };
            let Upload::Event(event) = upload else {
                continue;
            };
            let (event, answer_id) = match *event {
                ControlEvent::Session {
                    event, answer_id, ..
                } => (event, answer_id),
                ControlEvent::Goal { .. } => {
                    if let Some(command) = on_event(Seen::Handled) {
                        commands.send(command).await.unwrap();
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(command) = on_event(Seen::Event(&event)) {
                commands.send(command).await.unwrap();
            }
            let ending = matches!(event, AgentEvent::TurnComplete | AgentEvent::Aborted { .. });
            let done = ending && answer_id.as_deref() == Some(last);
            seen.push((answer_id, event));
            if done {
                return seen;
            }
        }
    }

    fn endings(seen: &[(Option<String>, AgentEvent)]) -> Vec<&str> {
        seen.iter()
            .filter(|(_, event)| matches!(event, AgentEvent::TurnComplete))
            .map(|(id, _)| id.as_deref().unwrap_or("-"))
            .collect()
    }

    fn text_of(seen: &[(Option<String>, AgentEvent)], id: &str) -> String {
        seen.iter()
            .filter(|(answer, _)| answer.as_deref() == Some(id))
            .filter_map(|(_, event)| match event {
                AgentEvent::TextDelta(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn typed_by_another(text: &str, id: &str, steer: bool) -> SessionCommand {
        SessionCommand::Input(answers::Input {
            text: text.into(),
            answer_id: Some(id.into()),
            attachments: Vec::new(),
            steer,
            ask_every_tool: true,
            ocr_model: None,
            mentioned_connectors: Vec::new(),
            trace: None,
            invoke: None,
        })
    }

    /// Spec: a turn the person stops while a tool of it is still running
    /// ends at once, with `Aborted`: the tool is stopped with it rather than
    /// waited for, so the server, which stops a host whose stopped turn does
    /// not end within its grace (and every answer that host is writing with
    /// it), never has to. The tool would run for ten minutes, so a turn that
    /// waited for it never ends within the test's bound, however loaded the
    /// host.
    #[tokio::test]
    async fn a_turn_stopped_while_its_tool_runs_ends_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            r#"
responses:
  - match_type: contains
    pattern: "wait for it"
    tool_calls:
      - id: hangs
        tool: shell
        args:
          shell_command: "sleep 600"
    after_tool_reply: "never"
"#,
        )
        .await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed("wait for it", "a", false))
            .await
            .unwrap();
        let mut stopped = false;
        let seen = events_until_ended(
            &mut sent,
            &mut asked,
            &commands,
            |seen| match seen {
                Seen::Event(AgentEvent::ToolCallStarted(_))
                    if !std::mem::replace(&mut stopped, true) =>
                {
                    Some(SessionCommand::Cancel(None))
                }
                _ => None,
            },
            "a",
        )
        .await;
        task.abort();
        assert!(stopped, "the tool started");
        assert!(
            matches!(seen.last(), Some((_, AgentEvent::Aborted { .. }))),
            "the turn ended stopped: {seen:?}"
        );
    }

    /// Spec (ADR 0008): in a host confined to its folder, a session's tools
    /// (the shell's commands and the file tools alike) work in the folder
    /// and reach nothing outside it, whatever the server asks of them.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_confined_hosts_session_reaches_its_folder_and_nothing_outside() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let outside = root.path().join("outside");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let (project, outside) = (
            project.canonicalize().unwrap(),
            outside.canonicalize().unwrap(),
        );
        std::fs::write(outside.join("secret.txt"), "the person's secret").unwrap();
        let audit = sven_bootstrap::default_audit_log(Some(&project));
        std::fs::create_dir_all(audit.parent().unwrap()).unwrap();
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&audit)
            .unwrap();
        let reach = crate::sandbox::folder::FolderReach {
            working_dir: project.clone(),
            host_dirs: sven_roots::cache_dir()
                .map(|c| c.join("sven"))
                .into_iter()
                .collect(),
            host_files: vec![audit],
            ..Default::default()
        };
        let script = format!(
            r#"
responses:
  - match_type: contains
    pattern: "reach out"
    tool_calls:
      - id: made
        tool: shell
        args:
          shell_command: "echo made > '{project}/made.txt'"
      - id: stolen
        tool: shell
        args:
          shell_command: "cat '{outside}/secret.txt' > '{project}/stolen.txt'"
      - id: read
        tool: read_file
        args:
          path: "{outside}/secret.txt"
      - id: planted
        tool: write_file
        args:
          path: "{outside}/planted.txt"
          text: "planted"
    after_tool_reply: "done"
"#,
            project = project.display(),
            outside = outside.display()
        );
        let dir = project.clone();
        let results = std::thread::spawn(move || {
            reach.confine().expect("this kernel confines");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async move {
                let (actor, mut sent, mut asked) = scripted_session(&dir, &script).await;
                let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
                let task = tokio::spawn(actor.run(inbox));
                commands.send(typed("reach out", "a", false)).await.unwrap();
                let seen =
                    events_until_ended(&mut sent, &mut asked, &commands, |_| None, "a").await;
                task.abort();
                seen.into_iter()
                    .filter_map(|(_, event)| match event {
                        AgentEvent::ToolCallFinished { output, .. } => Some(output),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
        })
        .join()
        .expect("the confined side holds");
        assert_eq!(results.len(), 4, "every call ran: {results:?}");
        assert_eq!(
            std::fs::read_to_string(project.join("made.txt")).unwrap(),
            "made\n"
        );
        assert!(
            !std::fs::read_to_string(project.join("stolen.txt"))
                .unwrap_or_default()
                .contains("secret"),
            "a command read outside the folder"
        );
        assert!(
            !results
                .iter()
                .any(|output| output.contains("the person's secret")),
            "a tool read outside the folder: {results:?}"
        );
        assert!(
            !outside.join("planted.txt").exists(),
            "a tool wrote outside the folder"
        );
    }

    /// Spec: a turn the person stops while a call of it waits for their
    /// approval ends at once, and its question is withdrawn: the next turn's
    /// calls are asked about in their own right, never queued behind a
    /// question nobody will answer. Nobody ever answers the first question,
    /// so a turn that waited for it never ends at all.
    #[tokio::test]
    async fn a_turn_stopped_while_a_call_waits_for_approval_leaves_nothing_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            r#"
responses:
  - match_type: contains
    pattern: "first"
    tool_calls:
      - id: gated
        tool: shell
        args:
          shell_command: "echo one"
    after_tool_reply: "first done"
  - match_type: contains
    pattern: "second"
    tool_calls:
      - id: again
        tool: shell
        args:
          shell_command: "echo two"
    after_tool_reply: "second done"
"#,
        )
        .await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed_by_another("first", "a", false))
            .await
            .unwrap();
        let mut seen = Vec::new();
        let mut asks = Vec::new();
        let mut stopped = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let upload = tokio::select! {
                upload = sent.recv() => upload.expect("the session is alive"),
                Some(ask) = asked.recv() => {
                    if let ControlEvent::ToolNeedsApproval { call_id, answer_id, .. } = ask {
                        asks.push(answer_id.clone());
                        if answer_id.as_deref() == Some("a") {
                            // Left unanswered: the person stops the turn instead.
                            stopped = true;
                            commands.send(SessionCommand::Cancel(None)).await.unwrap();
                        } else {
                            commands.send(SessionCommand::Decide { call_id, answer: Permission::Allowed }).await.unwrap();
                        }
                    }
                    continue;
                }
                () = tokio::time::sleep_until(deadline) => panic!("b did not end in time: {seen:?}, asked {asks:?}"),
            };
            let Upload::Event(event) = upload else {
                continue;
            };
            let ControlEvent::Session {
                event, answer_id, ..
            } = *event
            else {
                continue;
            };
            if matches!(event, AgentEvent::Aborted { .. }) && answer_id.as_deref() == Some("a") {
                assert!(stopped, "asked before it was stopped");
                commands
                    .send(typed_by_another("second", "b", false))
                    .await
                    .unwrap();
            }
            let done =
                matches!(event, AgentEvent::TurnComplete) && answer_id.as_deref() == Some("b");
            seen.push((answer_id, event));
            if done {
                break;
            }
        }
        task.abort();
        assert_eq!(asks, [Some("a".to_string()), Some("b".to_string())]);
        assert!(text_of(&seen, "b").contains("second done"), "{seen:?}");
    }

    /// Spec (the server's model of shared turns): a message someone the
    /// conversation is shared with sent while the owner's turn runs never
    /// steers it: it is answered as a turn of its own, after it, and that
    /// turn puts even a file read to the server, naming its own answer; the
    /// owner's turn reads unasked as before.
    #[tokio::test]
    async fn another_persons_message_never_rides_on_the_owners_turn() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("notes.txt"), "owner's notes").unwrap();
        let (actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            &format!(
                r#"
responses:
  - match_type: contains
    pattern: "show me the notes"
    tool_calls:
      - id: theirs
        tool: read_file
        args:
          path: "notes.txt"
    after_tool_reply: "their answer"
  - match_type: contains
    pattern: "tidy the notes"
    tool_calls:
      - id: mine
        tool: read_file
        args:
          path: "notes.txt"
      - id: slow
        tool: shell
        args:
          shell_command: "{gated}"
    after_tool_reply: "owner answer"
"#,
                gated = gated(dir.path())
            ),
        )
        .await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed("tidy the notes", "a", false))
            .await
            .unwrap();
        let mut sent_theirs = false;
        let mut asks: Vec<(String, String, Option<String>)> = Vec::new();
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            let upload = tokio::select! {
                upload = sent.recv() => upload.expect("the session is alive"),
                Some(ask) = asked.recv() => {
                    if let ControlEvent::ToolNeedsApproval { call_id, tool_name, answer_id, .. } = ask {
                        asks.push((call_id.clone(), tool_name, answer_id));
                        commands.send(SessionCommand::Decide { call_id, answer: Permission::Allowed }).await.unwrap();
                    }
                    continue;
                }
                () = tokio::time::sleep_until(deadline) => panic!("b did not end in time: {seen:?}"),
            };
            let Upload::Event(event) = upload else {
                continue;
            };
            let (event, answer_id) = match *event {
                ControlEvent::Session {
                    event, answer_id, ..
                } => (event, answer_id),
                // The message is with the session: the owner's tool may end.
                ControlEvent::Goal { .. } => {
                    open_gate(dir.path());
                    continue;
                }
                _ => continue,
            };
            if matches!(event, AgentEvent::ToolCallStarted(_))
                && !std::mem::replace(&mut sent_theirs, true)
            {
                // Sent to steer, by someone else, while the owner's tool runs.
                commands
                    .send(typed_by_another("show me the notes", "b", true))
                    .await
                    .unwrap();
                commands.send(SessionCommand::ReportGoal).await.unwrap();
            }
            let done =
                matches!(event, AgentEvent::TurnComplete) && answer_id.as_deref() == Some("b");
            seen.push((answer_id, event));
            if done {
                break;
            }
        }
        task.abort();
        assert_eq!(
            endings(&seen),
            ["a", "b"],
            "answered after the owner's turn, as its own: {seen:?}"
        );
        assert!(text_of(&seen, "a").contains("owner answer"));
        assert!(text_of(&seen, "b").contains("their answer"));
        let reads: Vec<_> = asks
            .iter()
            .filter(|(_, tool, _)| tool == "read_file")
            .collect();
        assert_eq!(
            reads
                .iter()
                .map(|(call, _, answer)| (call.as_str(), answer.as_deref()))
                .collect::<Vec<_>>(),
            [("theirs", Some("b"))],
            "only the other person's read asks, naming their answer: {asks:?}"
        );
    }

    /// The person sends a message while a tool runs, to steer the turn. The
    /// turn is not stopped: it takes the message after the tool's result,
    /// the answer it was writing ends there, and what it writes next is the
    /// steering message's answer, which ends once with the turn.
    #[tokio::test]
    async fn a_steering_message_is_answered_by_the_running_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            &format!(
                r#"
responses:
  - match_type: contains
    pattern: "use the new lexer"
    reply: "lexer answer"
  - match_type: contains
    pattern: "fix the parser"
    tool_calls:
      - id: slow
        tool: shell
        args:
          shell_command: "{gated}"
    after_tool_reply: "parser answer"
"#,
                gated = gated(dir.path())
            ),
        )
        .await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed("fix the parser", "a", false))
            .await
            .unwrap();
        let later = commands.clone();
        let mut steered = false;
        let seen = events_until_ended(
            &mut sent,
            &mut asked,
            &commands,
            |seen| match seen {
                Seen::Event(AgentEvent::ToolCallStarted(_))
                    if !std::mem::replace(&mut steered, true) =>
                {
                    later
                        .try_send(typed("use the new lexer", "b", true))
                        .unwrap();
                    Some(SessionCommand::ReportGoal)
                }
                Seen::Handled => {
                    open_gate(dir.path());
                    None
                }
                Seen::Event(_) => None,
            },
            "b",
        )
        .await;
        task.abort();

        assert_eq!(
            endings(&seen),
            ["a", "b"],
            "each answer ends once, in order: {seen:?}"
        );
        let at = seen
            .iter()
            .position(|(_, event)| matches!(event, AgentEvent::Steered { .. }))
            .expect("the turn says it took the message");
        assert_eq!(seen[at].0.as_deref(), Some("b"));
        assert!(
            seen[..at].iter().all(|(id, _)| id.as_deref() == Some("a")),
            "everything before it is the first answer's: {seen:?}"
        );
        assert_eq!(text_of(&seen, "b"), "lexer answer");
        assert!(
            !seen.iter().any(
                |(_, e)| matches!(e, AgentEvent::TextDelta(t) if t.contains("A turn is running"))
            ),
            "never refused: {seen:?}"
        );
    }

    /// A message sent while a turn still runs (one stopped, winding a long
    /// tool down; or one that never stopped) is queued, not refused: it is
    /// answered as soon as that turn ends, and its answer ends once.
    #[tokio::test]
    async fn a_message_sent_while_a_turn_runs_is_answered_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            r#"
responses:
  - match_type: contains
    pattern: "do not use the toolkit"
    reply: "running it as asked"
"#,
        )
        .await;
        actor.asking = Some("a".into());
        actor.expect_ending();
        actor.asking = None;
        actor.state(SessionState::Running).await;
        let events = actor.events_tx.clone();
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed("do not use the toolkit", "b", false))
            .await
            .unwrap();
        let mut seen = handled(&mut sent, &commands).await;
        events.send(AgentEvent::TurnComplete).await.unwrap();
        seen.extend(events_until_ended(&mut sent, &mut asked, &commands, |_| None, "b").await);
        task.abort();

        assert_eq!(
            endings(&seen),
            ["a", "b"],
            "each answer ends once, in order: {seen:?}"
        );
        assert_eq!(text_of(&seen, "b"), "running it as asked");
        assert!(
            !seen.iter().any(
                |(_, e)| matches!(e, AgentEvent::TextDelta(t) if t.contains("A turn is running"))
            ),
            "never refused: {seen:?}"
        );
    }

    /// A message over the limit every client keeps to never reaches the
    /// model: its answer ends at once, saying its size and to attach it.
    #[tokio::test]
    async fn a_message_over_the_limit_is_refused_saying_to_attach_it() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            r#"
responses:
  - match_type: contains
    pattern: "a"
    reply: "the model read it"
"#,
        )
        .await;
        let (journals, conversation) = (actor.context.sessions.journal_root(), actor.id);
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        let long = "a".repeat(sven_vocab::message::MAX_MESSAGE_BYTES + 1);
        commands.send(typed(&long, "b", false)).await.unwrap();
        let seen = events_until_ended(&mut sent, &mut asked, &commands, |_| None, "b").await;
        task.abort();

        // The refusal is the conversation's record too.
        let entries = sven_journal::read(&journals, &conversation.to_string()).unwrap();
        assert!(
            entries.iter().any(|e| matches!(&e.body,
                sven_journal::Body::CommandRefused { request_id, command, .. }
                    if request_id == "b" && command == "message")),
            "{entries:?}"
        );

        assert_eq!(endings(&seen), ["b"], "{seen:?}");
        assert!(
            seen.iter().any(|(_, e)| matches!(e, AgentEvent::Error(m)
                if m == &sven_vocab::message::too_long(long.len()))),
            "refused, naming the size and the way out: {seen:?}"
        );
        assert!(
            !text_of(&seen, "b").contains("the model read it"),
            "{seen:?}"
        );
    }

    /// A steering message the turn ends without taking (it was past its last
    /// step) is not lost: it is answered next, as a message of its own.
    #[tokio::test]
    async fn a_steering_message_the_turn_missed_is_answered_next() {
        let dir = tempfile::tempdir().unwrap();
        let (mut actor, mut sent, mut asked) = scripted_session(
            dir.path(),
            r#"
responses:
  - match_type: contains
    pattern: "use the new lexer"
    reply: "lexer answer"
"#,
        )
        .await;
        // A turn the host is still writing answer "a" of, whose session has
        // already come to rest: the steering message reaches nothing.
        actor.asking = Some("a".into());
        actor.expect_ending();
        actor.asking = None;
        actor.state(SessionState::Running).await;
        let events = actor.events_tx.clone();
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands
            .send(typed("use the new lexer", "b", true))
            .await
            .unwrap();
        let mut seen = handled(&mut sent, &commands).await;
        events.send(AgentEvent::TurnComplete).await.unwrap();
        seen.extend(events_until_ended(&mut sent, &mut asked, &commands, |_| None, "b").await);
        task.abort();

        assert_eq!(endings(&seen), ["a", "b"], "{seen:?}");
        assert_eq!(text_of(&seen, "b"), "lexer answer");
    }

    /// The script the stop tests in `dir` share: "slow" runs a tool that ends
    /// once the test opens its gate, "hang" one that never ends, anything
    /// else is answered at once.
    fn stop_script(dir: &std::path::Path) -> String {
        format!(
            r#"
responses:
  - match_type: contains
    pattern: "slow"
    tool_calls:
      - id: slow
        tool: shell
        args:
          shell_command: "{gated}"
    after_tool_reply: "slow done"
  - match_type: contains
    pattern: "hang"
    tool_calls:
      - id: hangs
        tool: shell
        args:
          shell_command: "sleep 600"
    after_tool_reply: "never"
  - match_type: contains
    pattern: "second"
    reply: "second done"
"#,
            gated = gated(dir)
        )
    }

    /// Spec (TurnStops.tla `StopOnlyAsked`): a stop names the answer it
    /// stops. One for an answer that already ended, arriving late (a second
    /// click, a page that had not caught up), stops nothing: the turn
    /// running now goes on to its end.
    #[tokio::test]
    async fn a_late_stop_for_an_answer_that_ended_stops_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) =
            scripted_session(dir.path(), &stop_script(dir.path())).await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands.send(typed("second", "a", false)).await.unwrap();
        events_until_ended(&mut sent, &mut asked, &commands, |_| None, "a").await;
        commands.send(typed("slow", "b", false)).await.unwrap();
        let later = commands.clone();
        let mut once = true;
        let seen = events_until_ended(
            &mut sent,
            &mut asked,
            &commands,
            |seen| match seen {
                Seen::Event(AgentEvent::ToolCallStarted(_)) if std::mem::take(&mut once) => {
                    later
                        .try_send(SessionCommand::Cancel(Some("a".into())))
                        .unwrap();
                    Some(SessionCommand::ReportGoal)
                }
                Seen::Handled => {
                    open_gate(dir.path());
                    None
                }
                Seen::Event(_) => None,
            },
            "b",
        )
        .await;
        task.abort();
        assert!(
            matches!(seen.last(), Some((_, AgentEvent::TurnComplete))),
            "b ran to its end: {seen:?}"
        );
        assert!(text_of(&seen, "b").contains("slow done"), "{seen:?}");
    }

    /// Spec (TurnStops.tla `StopOnlyAsked`): a stop for a message waiting
    /// behind the running turn drops that message, which is reported
    /// stopped and never answered, and leaves the running turn alone.
    #[tokio::test]
    async fn a_stop_for_a_waiting_message_drops_it_and_the_turn_goes_on() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) =
            scripted_session(dir.path(), &stop_script(dir.path())).await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands.send(typed("slow", "a", false)).await.unwrap();
        let later = commands.clone();
        let mut once = true;
        // a's tool runs until b and its stop are handled, so b's stop is
        // reported before a's end.
        let mut all = events_until_ended(
            &mut sent,
            &mut asked,
            &commands,
            |seen| match seen {
                Seen::Event(AgentEvent::ToolCallStarted(_)) if std::mem::take(&mut once) => {
                    later.try_send(typed("second", "b", false)).unwrap();
                    later
                        .try_send(SessionCommand::Cancel(Some("b".into())))
                        .unwrap();
                    Some(SessionCommand::ReportGoal)
                }
                Seen::Handled => {
                    open_gate(dir.path());
                    None
                }
                Seen::Event(_) => None,
            },
            "a",
        )
        .await;
        // A message sent after a's end is answered after anything still
        // waiting: b, had it been kept, would be answered before c ends.
        commands.send(typed("second", "c", false)).await.unwrap();
        all.extend(events_until_ended(&mut sent, &mut asked, &commands, |_| None, "c").await);
        task.abort();
        assert!(
            all.iter().any(
                |(id, e)| id.as_deref() == Some("b") && matches!(e, AgentEvent::Aborted { .. })
            ),
            "b is reported stopped: {all:?}"
        );
        assert!(
            text_of(&all, "a").contains("slow done"),
            "a ran to its end: {all:?}"
        );
        assert!(
            text_of(&all, "b").is_empty(),
            "b was never answered: {all:?}"
        );
    }

    /// Spec (TurnStops.tla `DoneMeansAnswered`, `SteersOutliveStop`): a
    /// message sent to steer a turn that is then stopped before it took the
    /// message is not lost with it: it is answered next, as its own turn.
    #[tokio::test]
    async fn a_message_steered_into_a_stopped_turn_is_answered_next() {
        let dir = tempfile::tempdir().unwrap();
        let (actor, mut sent, mut asked) =
            scripted_session(dir.path(), &stop_script(dir.path())).await;
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        commands.send(typed("hang", "a", false)).await.unwrap();
        let later = commands.clone();
        let mut once = true;
        let seen = tokio::time::timeout(
            Duration::from_secs(30),
            events_until_ended(
                &mut sent,
                &mut asked,
                &commands,
                |seen| match seen {
                    Seen::Event(AgentEvent::ToolCallStarted(_)) if std::mem::take(&mut once) => {
                        later.try_send(typed("second", "b", true)).unwrap();
                        Some(SessionCommand::Cancel(Some("a".into())))
                    }
                    _ => None,
                },
                "b",
            ),
        )
        .await
        .expect("b is answered");
        task.abort();
        assert!(
            seen.iter().any(
                |(id, e)| id.as_deref() == Some("a") && matches!(e, AgentEvent::Aborted { .. })
            ),
            "a was stopped: {seen:?}"
        );
        assert!(
            text_of(&seen, "b").contains("second done"),
            "b was answered: {seen:?}"
        );
    }

    /// Spec (TurnStops.tla `EverySettles`, `GiveUpRests`): a turn whose
    /// ending never reaches the host (the agent came to rest, the ending was
    /// lost) does not keep the host busy for good: once the agent has been
    /// at rest for the hold limit, the host ends the answer itself and
    /// answers the next message.
    #[tokio::test]
    async fn a_turn_whose_ending_is_lost_is_ended_once_the_agent_rests() {
        let dir = tempfile::tempdir().unwrap();
        let (mut actor, mut sent, mut asked) =
            scripted_session(dir.path(), &stop_script(dir.path())).await;
        // A turn running as answer "a", whose agent then comes to rest with
        // no ending announced.
        actor.answers.expect(Some("a".into()));
        actor.working = true;
        let agent = actor.events_tx.clone();
        let (commands, inbox) = mpsc::channel(SESSION_QUEUE);
        let task = tokio::spawn(actor.run(inbox));
        agent
            .send(AgentEvent::Transition {
                from: "Generating".into(),
                to: "Idle".into(),
                event: "UserCancelled".into(),
            })
            .await
            .unwrap();
        commands.send(typed("second", "b", false)).await.unwrap();
        let seen = tokio::time::timeout(
            answers::HOLD_LIMIT + Duration::from_secs(30),
            events_until_ended(&mut sent, &mut asked, &commands, |_| None, "b"),
        )
        .await
        .expect("b is answered after the lost ending");
        task.abort();
        assert!(
            seen.iter().any(|(id, e)| id.as_deref() == Some("a")
                && matches!(e, AgentEvent::Aborted { .. } | AgentEvent::TurnComplete)),
            "a was ended: {seen:?}"
        );
        assert!(text_of(&seen, "b").contains("second done"), "{seen:?}");
    }

    mod early_session;
    mod journal_upload;
    mod log_content;
    mod loop_commands;
    mod loop_person;
    mod model_free;
    mod served_skills;
    mod start_stages;
    mod stored_content;
}
