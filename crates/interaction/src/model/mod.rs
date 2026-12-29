// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The model: journal entries and live frames folded into a [`Snapshot`].
//!
//! Two sources feed it. With [`Source::Record`] the entries come from the
//! service that keeps the journal and the frames only show what is still in
//! flight. With [`Source::Events`] (a session that runs here) the model
//! derives the entries from the frames itself, with the journal's own fold
//! ([`EventFold`]), so the snapshot is the one the journal would give.
//!
//! The rules that make every surface agree (SL-SPEC-004 6.2):
//! * an entry is applied once, by its sequence number;
//! * a completed entry replaces the frames of its part, and a later frame of
//!   a completed part is ignored;
//! * a frame is placed by its answer, reply and offset, so a duplicate
//!   changes nothing and a gap marks the snapshot stale;
//! * messages are matched by their answer, never by their text.

mod frames;
mod loop_entries;
mod notes;
mod parts;
mod threads;

use std::collections::{HashMap, HashSet};

use sven_journal::{AttemptOutcome, Body, Entry, EventFold, RunConclusion, MAIN_THREAD};
use sven_vocab::harness::HarnessEvent;

use crate::frame::{Frame, PartTracker};
use crate::snapshot::{
    ArtifactView, Attention, CommandStatus, CommandView, Conclusion, Connection, Lifecycle,
    Message, MessageState, Part, Role, RunView, Snapshot, StepKey, StepStatus, StepView, ToolCall,
    ToolStatus,
};
use parts::{goal_view, message_key, of_result, set_words, shown, tool_part};

/// Where the model's entries come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// From the service that keeps the journal: frames are live only.
    Record,
    /// Derived here from the frames, with the journal's fold.
    Events,
}

/// What the model knows of one answer's replies from its entries.
#[derive(Debug, Default, Clone)]
struct AnswerReplies {
    /// Replies recorded by entries so far.
    committed: u32,
    /// The answer's last entry belongs to the reply still being recorded (an
    /// assistant message or one of its calls), so a call joins that reply.
    open: bool,
}

/// The interaction model of one conversation thread.
#[derive(Debug)]
pub struct Model {
    source: Source,
    snapshot: Snapshot,
    tracker: PartTracker,
    fold: EventFold,
    replies: HashMap<String, AnswerReplies>,
    /// Answers that ended: a late frame of one changes nothing.
    ended: HashSet<String>,
    /// Turns of a session without answer ids, counted by the person's
    /// messages, so each turn's answer has a key of its own.
    turn: u64,
    /// The last entry, of any thread, that nested threads took note of.
    threads_seq: u64,
    /// When the entry being applied was written, in milliseconds; none for
    /// what is derived from live frames.
    at_ms: Option<u64>,
}

impl Model {
    /// A model of `thread` fed from `source`.
    #[must_use]
    pub fn new(source: Source, thread: impl Into<String>) -> Self {
        Self {
            source,
            snapshot: Snapshot {
                thread: thread.into(),
                ..Snapshot::default()
            },
            tracker: PartTracker::default(),
            fold: EventFold::default(),
            replies: HashMap::new(),
            ended: HashSet::new(),
            turn: 0,
            threads_seq: 0,
            at_ms: None,
        }
    }

    /// A model of the main thread fed from `source`.
    #[must_use]
    pub fn main(source: Source) -> Self {
        Self::new(source, MAIN_THREAD)
    }

    #[must_use]
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    /// Applies journal entries, each once by its sequence number.
    pub fn apply_entries(&mut self, entries: &[Entry]) {
        for entry in entries {
            self.track_threads(entry);
            if entry.seq <= self.snapshot.seq || entry.thread != self.snapshot.thread {
                continue;
            }
            self.snapshot.seq = entry.seq;
            self.at_ms = Some(entry.at_ms);
            self.apply_body(entry.seq, entry.answer_id.as_deref(), &entry.body);
            self.at_ms = None;
        }
    }

    /// The surface is still reading the journal (`true`) or has read it: the
    /// loop pane says "Loading the plan" until then.
    pub fn loading(&mut self, loading: bool) {
        self.snapshot.loading = loading;
    }

    /// Applies live frames.
    pub fn apply_frames(&mut self, frames: &[Frame]) {
        for frame in frames {
            let frame = self.tracker.stamp(frame.clone());
            self.apply_frame(&frame);
            if self.source == Source::Events {
                let thread = self.snapshot.thread.clone();
                for folded in self.fold.observe(&frame.event, &thread) {
                    self.note_thread_entry(&folded.thread, &folded.body, None);
                    if folded.thread == thread {
                        self.snapshot.seq += 1;
                        let seq = self.snapshot.seq;
                        self.apply_body(seq, frame.answer_id.as_deref(), &folded.body);
                    }
                }
            }
        }
    }

    /// The person sent `text` from this surface. With [`Source::Events`] it
    /// is the turn's message, as the journal records it; with
    /// [`Source::Record`] it shows at once and the recorded message of the
    /// same answer replaces it, matched by the answer, never by the text.
    /// The person marked `path` reviewed (TUI-21): what the journal records
    /// as [`Body::Reviewed`], applied at once by a surface that feeds
    /// [`Source::Events`]. A later change to the file clears it.
    pub fn reviewed(&mut self, path: &str) {
        let changes = crate::changes::changes_to(&self.snapshot, path);
        self.snapshot.reviewed.insert(path.to_string(), changes);
    }

    pub fn sent(&mut self, answer: Option<&str>, text: &str) {
        let body = Body::message(Role::User, text);
        match self.source {
            Source::Events => {
                self.snapshot.seq += 1;
                let seq = self.snapshot.seq;
                self.apply_body(seq, answer, &body);
            }
            Source::Record => {
                if answer.is_none() {
                    self.turn += 1;
                }
                let key = self.answer_key(answer);
                let message = self.message(&key, Role::User, answer, MessageState::Complete);
                if message.entry.is_none() {
                    message.parts = vec![Part::Text {
                        reply: 0,
                        text: text.to_string(),
                        complete: true,
                    }];
                }
            }
        }
    }

    /// The surface sent a command with `request_id`.
    pub fn submitted(&mut self, request_id: &str, command: &str) {
        self.snapshot.commands.insert(
            request_id.to_string(),
            CommandView {
                request_id: request_id.to_string(),
                command: command.to_string(),
                status: CommandStatus::Pending,
                reason: None,
            },
        );
    }

    /// The surface does not know whether the command arrived (a timeout): it
    /// asks for its state before it sends another (CMD-3).
    pub fn unknown(&mut self, request_id: &str) {
        if let Some(c) = self.snapshot.commands.get_mut(request_id) {
            if c.status == CommandStatus::Pending {
                c.status = CommandStatus::Unknown;
            }
        }
    }

    /// The connection to where the conversation runs changed. A lost
    /// connection never fails the work (IM-8).
    pub fn connection(&mut self, connection: Connection) {
        self.snapshot.connection = connection;
    }

    /// The surface read the entries again after a loss: frames may be
    /// placed again.
    pub fn refreshed(&mut self) {
        self.snapshot.stale = false;
    }

    /// The key of the answer an entry or frame belongs to.
    fn answer_key(&self, answer: Option<&str>) -> String {
        match answer {
            Some(id) => id.to_string(),
            None => format!("turn{}", self.turn),
        }
    }

    // --- entries -----------------------------------------------------------

    fn apply_body(&mut self, seq: u64, answer: Option<&str>, body: &Body) {
        let key = self.answer_key(answer);
        let in_reply = matches!(
            body,
            Body::Message {
                role: Role::Assistant,
                ..
            } | Body::ToolCall { .. }
        );
        match body {
            Body::Message {
                role: Role::User,
                content,
                attachments,
                ..
            } => {
                if answer.is_none() {
                    self.turn += 1;
                }
                let key = self.answer_key(answer);
                let message = self.message(&key, Role::User, answer, MessageState::Complete);
                message.entry.get_or_insert(seq);
                message.state = MessageState::Complete;
                message.attachments = attachments.len();
                message.parts = vec![Part::Text {
                    reply: 0,
                    text: shown(content),
                    complete: true,
                }];
            }
            Body::Message {
                role: Role::Assistant,
                content,
                reasoning,
                ..
            } => {
                let replies = self.replies.entry(key.clone()).or_default();
                let reply = replies.committed;
                replies.committed += 1;
                let message = self.message(&key, Role::Assistant, answer, MessageState::Streaming);
                message.entry.get_or_insert(seq);
                if let Some(reasoning) = reasoning {
                    set_words(message, reply, true, &shown(reasoning));
                }
                set_words(message, reply, false, &shown(content));
            }
            Body::Message {
                role,
                content,
                origin,
                ..
            } => {
                self.snapshot.messages.push(Message {
                    key: format!("entry:{seq}"),
                    role: *role,
                    answer_id: answer.map(str::to_string),
                    entry: Some(seq),
                    state: MessageState::Complete,
                    parts: vec![Part::Text {
                        reply: 0,
                        text: shown(content),
                        complete: true,
                    }],
                    attachments: 0,
                    origin: origin.clone(),
                });
            }
            Body::ToolCall {
                call_id,
                tool,
                arguments,
            } => {
                let replies = self.replies.entry(key.clone()).or_default();
                if !replies.open {
                    replies.committed += 1;
                }
                let reply = replies.committed - 1;
                let step = self.snapshot.running_step().cloned();
                let message = self.message(&key, Role::Assistant, answer, MessageState::Streaming);
                message.entry.get_or_insert(seq);
                let call = tool_part(message, call_id, tool, reply, step);
                call.arguments = shown(arguments);
            }
            Body::ToolResult {
                call_id,
                is_error,
                output,
                shown: returned,
                entities,
                ..
            } => {
                if let Some(call) = self.find_call(call_id) {
                    call.entities.clone_from(entities);
                    call.status = if *is_error {
                        ToolStatus::Failed
                    } else {
                        ToolStatus::Succeeded
                    };
                    call.output = Some(shown(of_result(output, returned.as_ref())));
                    call.progress = None;
                }
            }
            Body::ApprovalAsked {
                call_id,
                tool,
                capability,
            } => {
                self.attend(Attention::Approval {
                    call_id: call_id.clone(),
                    tool: tool.clone(),
                    capability: capability.clone(),
                });
            }
            Body::ApprovalAnswered { call_id, .. } => self.settle(&format!("approval:{call_id}")),
            Body::QuestionAsked { id, questions, .. } => {
                self.attend(Attention::Question {
                    id: id.clone(),
                    questions: questions.clone(),
                });
            }
            Body::QuestionAnswered { id, .. } => self.settle(&format!("question:{id}")),
            Body::GoalSet { goal } | Body::GoalChanged { goal, .. } => {
                self.snapshot.goal = Some(goal_view(goal, None, false));
            }
            Body::GoalCleared { .. } => self.snapshot.goal = None,
            Body::GoalMet {
                goal,
                by,
                run,
                step,
            } => {
                let view = goal_view(goal, by.clone(), by.is_some());
                match (run, step) {
                    (Some(run), Some(step)) => {
                        if let Some(s) = self.latest_step(run, step) {
                            s.goal = Some(view);
                        }
                    }
                    _ => self.snapshot.goal = Some(view),
                }
            }
            Body::GoalGivenUp { goal, .. } => {
                self.snapshot.goal = Some(goal_view(goal, None, false))
            }
            Body::RunStarted {
                run, plan_digest, ..
            } => {
                if let Some(r) = self.run(run) {
                    r.lifecycle = Lifecycle::Running;
                    r.conclusion = None;
                } else {
                    self.snapshot.runs.push(RunView {
                        run: run.clone(),
                        plan_digest: plan_digest.clone(),
                        lifecycle: Lifecycle::Running,
                        conclusion: None,
                        reason: None,
                        continues: None,
                        continued_by: None,
                        carried: 0,
                        started_ms: self.at_ms,
                        ended_ms: None,
                        steps: Vec::new(),
                    });
                }
            }
            Body::RunContinued {
                run,
                from_run,
                carried,
            } => {
                if let Some(r) = self.run(run) {
                    r.continues = Some(from_run.clone());
                    r.carried = carried.len();
                }
                if let Some(r) = self.run(from_run) {
                    r.continued_by = Some(run.clone());
                }
            }
            Body::StepStarted {
                run,
                step,
                primitive,
                item,
                attempt,
                ..
            } => {
                let started_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    let previous = r
                        .steps
                        .iter()
                        .filter(|s| &s.key.step == step && &s.key.item == item)
                        .map(|s| s.key.attempt)
                        .max()
                        .unwrap_or(0);
                    r.steps.push(StepView {
                        key: StepKey {
                            run: run.clone(),
                            step: step.clone(),
                            item: item.clone(),
                            attempt: attempt.unwrap_or(previous + 1),
                        },
                        primitive: primitive.clone(),
                        status: StepStatus::Running,
                        reason: None,
                        goal: None,
                        verdict: None,
                        seq,
                        started_ms,
                        duration_ms: None,
                        passed: None,
                    });
                }
            }
            Body::AttemptEnded {
                run,
                step,
                outcome,
                item,
                reason,
                duration_ms,
                ..
            } => {
                let ended_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    if let Some(s) = r.steps.iter_mut().rev().find(|s| {
                        &s.key.step == step
                            && &s.key.item == item
                            && matches!(s.status, StepStatus::Running | StepStatus::Blocked)
                    }) {
                        s.status = match outcome {
                            AttemptOutcome::Completed => StepStatus::Completed,
                            AttemptOutcome::Skipped => StepStatus::Skipped,
                            AttemptOutcome::Failed => StepStatus::Failed,
                            AttemptOutcome::Retried | AttemptOutcome::Unknown => {
                                StepStatus::Retried
                            }
                        };
                        s.reason.clone_from(reason);
                        s.duration_ms = duration_ms.or_else(|| {
                            s.started_ms
                                .zip(ended_ms)
                                .map(|(from, to)| to.saturating_sub(from))
                        });
                    }
                }
            }
            Body::LoopRevisionAccepted { .. }
            | Body::LoopFilled { .. }
            | Body::LoopVerdict { .. } => {
                self.apply_loop_entry(answer, body);
            }
            Body::RunProgress { run, event } => self.apply_progress(run, event),
            Body::RunEnded {
                run,
                conclusion,
                reason,
                ..
            } => {
                let paused =
                    *conclusion == RunConclusion::Stopped && reason.as_deref() == Some("paused");
                let ended_ms = self.at_ms;
                if let Some(r) = self.run(run) {
                    r.reason.clone_from(reason);
                    if !paused {
                        r.ended_ms = ended_ms;
                    }
                    if paused {
                        r.lifecycle = Lifecycle::Paused;
                    } else {
                        r.lifecycle = Lifecycle::Ended;
                        r.conclusion = Some(match conclusion {
                            RunConclusion::Completed => Conclusion::Completed,
                            RunConclusion::Cancelled => Conclusion::Cancelled,
                            RunConclusion::Superseded => Conclusion::Superseded,
                            RunConclusion::Stopped => Conclusion::Stopped,
                            RunConclusion::Failed | RunConclusion::Unknown => Conclusion::Failed,
                        });
                        for s in &mut r.steps {
                            if s.status == StepStatus::Running {
                                s.status = StepStatus::Failed;
                            }
                        }
                    }
                }
                if !paused {
                    self.snapshot.attention.retain(|a| match a {
                        Attention::Gate { run: r, .. } | Attention::Uncertain { run: r, .. } => {
                            r != run
                        }
                        _ => true,
                    });
                }
            }
            Body::ArtifactPublished {
                run,
                step,
                path,
                digest,
                version,
            } => {
                self.snapshot.artifacts.push(ArtifactView {
                    path: path.clone(),
                    digest: digest.clone(),
                    version: version.clone(),
                    run: run.clone(),
                    step: step.clone(),
                });
            }
            Body::TurnEnded { stopped, partial } => {
                self.end_answer(&key, *stopped);
                if let (true, Some(partial)) = (*stopped, partial) {
                    let reply = self.replies.get(&key).map_or(0, |r| r.committed);
                    let message =
                        self.message(&key, Role::Assistant, answer, MessageState::Stopped);
                    set_words(message, reply, false, &shown(partial));
                }
                self.replies.remove(&key);
            }
            Body::Reviewed { path, .. } => self.reviewed(path),
            Body::SettingsChanged { model, mode, .. } => {
                if model.is_some() {
                    self.snapshot.settings.model.clone_from(model);
                }
                if mode.is_some() {
                    self.snapshot.settings.mode.clone_from(mode);
                }
            }
            Body::CommandAccepted {
                request_id,
                command,
                result,
                ..
            } => {
                if command == "loop.close" {
                    self.snapshot.plan = None;
                    self.snapshot.fills.clear();
                    self.snapshot.kept_stale.clear();
                }
                if command == "loop.keep_stale" {
                    if let Some(step) = result
                        .as_ref()
                        .and_then(|r| r.get("kept_stale"))
                        .and_then(serde_json::Value::as_str)
                    {
                        self.snapshot.kept_stale.insert(step.to_string(), seq);
                    }
                }
                self.command(request_id, command, CommandStatus::Accepted, None);
            }
            Body::CommandRefused {
                request_id,
                command,
                reason,
                ..
            } => {
                self.command(
                    request_id,
                    command,
                    CommandStatus::Refused,
                    Some(reason.clone()),
                );
            }
            Body::DiagnosticFlag {
                flag: sven_journal::DiagnosticKind::Error,
                detail,
                ..
            } => self.note(
                answer,
                Part::Error {
                    text: detail.clone(),
                },
            ),
            Body::ContextTransition {
                cause:
                    sven_journal::ContextCause::Compaction {
                        strategy,
                        tokens_before,
                        tokens_after,
                        round,
                    },
                summary,
                ..
            } => self.note(
                answer,
                Part::Compaction {
                    tokens_before: *tokens_before,
                    tokens_after: *tokens_after,
                    strategy: strategy.clone(),
                    round: *round,
                    summary: summary.as_ref().map(shown),
                },
            ),
            _ => {}
        }
        if !in_reply {
            if let Some(replies) = self.replies.get_mut(&key) {
                replies.open = false;
            }
        } else if let Some(replies) = self.replies.get_mut(&key) {
            replies.open = true;
        }
    }

    fn apply_progress(&mut self, run: &str, event: &HarnessEvent) {
        match event {
            HarnessEvent::PersonAsked {
                step,
                gate,
                instructions,
                evidence,
                role,
                subject,
            } => {
                self.attend(Attention::Gate {
                    run: run.to_string(),
                    step: step.clone(),
                    gate: gate.clone(),
                    instructions: instructions.clone(),
                    evidence: evidence.clone(),
                    role: role.clone(),
                    subject: subject.clone(),
                });
            }
            HarnessEvent::PersonAnswered { gate, .. } => self.settle(&format!("gate:{run}:{gate}")),
            HarnessEvent::Uncertain { step, task } => {
                self.attend(Attention::Uncertain {
                    run: run.to_string(),
                    step: step.clone(),
                    task: task.clone(),
                });
            }
            HarnessEvent::UncertainResolved { task, .. } => {
                self.settle(&format!("uncertain:{run}:{task}"))
            }
            HarnessEvent::Goal {
                step,
                goal,
                by,
                change,
            } => {
                let met_by_person = change == "met" && by.is_some();
                let view = goal_view(goal, by.clone(), met_by_person);
                if let Some(s) = self.latest_step(run, step) {
                    s.goal = (change != "cleared").then_some(view);
                }
            }
            HarnessEvent::GateEvaluated { step, passed, .. } => {
                if let Some(s) = self.latest_step(run, step) {
                    s.passed = Some(*passed);
                }
            }
            HarnessEvent::Verified { ok, .. } => {
                // The event does not name its step: it is the latest check
                // step of the run whose verdict is not known yet.
                if let Some(s) = self.run(run).and_then(|r| {
                    r.steps
                        .iter_mut()
                        .rev()
                        .find(|s| s.passed.is_none() && crate::pane::is_check_step(&s.key.step))
                }) {
                    s.passed = Some(*ok);
                }
            }
            _ => {}
        }
    }

    // --- helpers -----------------------------------------------------------

    /// The answer `key` ended: complete, or stopped before its end.
    fn end_answer(&mut self, key: &str, stopped: bool) {
        self.ended.insert(key.to_string());
        if let Some(m) = self.find_message(key, Role::Assistant) {
            m.state = if stopped {
                MessageState::Stopped
            } else {
                MessageState::Complete
            };
            for part in &mut m.parts {
                if let Part::Text { complete, .. } | Part::Reasoning { complete, .. } = part {
                    *complete = true;
                }
                if let Part::Tool(call) = part {
                    if call.status == ToolStatus::Running && stopped {
                        call.status = ToolStatus::Failed;
                    }
                }
            }
        }
        let ends_current = self
            .snapshot
            .activity
            .answer_id
            .as_deref()
            .is_none_or(|a| a == key)
            || key.starts_with("turn");
        if ends_current {
            self.snapshot.activity = Default::default();
        }
    }

    fn working(&mut self, answer: Option<&str>, doing: &str) {
        let activity = &mut self.snapshot.activity;
        activity.working = true;
        activity.answer_id = answer.map(str::to_string);
        activity.doing = Some(doing.to_string());
    }

    fn message(
        &mut self,
        key: &str,
        role: Role,
        answer: Option<&str>,
        state: MessageState,
    ) -> &mut Message {
        let wanted = message_key(key, role);
        let at = match self.snapshot.messages.iter().position(|m| m.key == wanted) {
            Some(at) => at,
            None => {
                // A person's message comes before the answer it starts, even
                // when the answer's words arrived first.
                let answer_at = (role == Role::User)
                    .then(|| message_key(key, Role::Assistant))
                    .and_then(|k| self.snapshot.messages.iter().position(|m| m.key == k));
                let at = answer_at.unwrap_or(self.snapshot.messages.len());
                self.snapshot.messages.insert(
                    at,
                    Message {
                        key: wanted,
                        role,
                        answer_id: answer.map(str::to_string),
                        entry: None,
                        state,
                        parts: Vec::new(),
                        attachments: 0,
                        origin: None,
                    },
                );
                at
            }
        };
        &mut self.snapshot.messages[at]
    }

    fn find_message(&mut self, key: &str, role: Role) -> Option<&mut Message> {
        let wanted = message_key(key, role);
        self.snapshot.messages.iter_mut().find(|m| m.key == wanted)
    }

    fn find_call(&mut self, call_id: &str) -> Option<&mut ToolCall> {
        self.snapshot.messages.iter_mut().rev().find_map(|m| {
            m.parts.iter_mut().find_map(|p| match p {
                Part::Tool(call) if call.call_id == call_id => Some(call),
                _ => None,
            })
        })
    }

    fn run(&mut self, run: &str) -> Option<&mut RunView> {
        self.snapshot.runs.iter_mut().find(|r| r.run == run)
    }

    fn latest_step(&mut self, run: &str, step: &str) -> Option<&mut StepView> {
        self.run(run)
            .and_then(|r| r.steps.iter_mut().rev().find(|s| s.key.step == step))
    }

    fn attend(&mut self, item: Attention) {
        let id = item.id();
        if !self.snapshot.attention.iter().any(|a| a.id() == id) {
            self.snapshot.attention.push(item);
        }
    }

    fn settle(&mut self, id: &str) {
        self.snapshot.attention.retain(|a| a.id() != id);
    }

    fn command(
        &mut self,
        request_id: &str,
        command: &str,
        status: CommandStatus,
        reason: Option<String>,
    ) {
        self.snapshot.commands.insert(
            request_id.to_string(),
            CommandView {
                request_id: request_id.to_string(),
                command: command.to_string(),
                status,
                reason,
            },
        );
    }
}
