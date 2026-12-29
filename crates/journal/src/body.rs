// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! What an entry says happened: the closed set of kinds this release writes
//! (JNL-3), and [`Body::Unknown`] for a kind a later release adds (JNL-8).
//!
//! Payloads that already have a type in `sven-vocab` (a goal, a compaction
//! strategy, a harness event) are carried as that type, so the journal adds
//! no second vocabulary for them.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_vocab::goal::Goal;
use sven_vocab::harness::HarnessEvent;
use sven_vocab::loop_plan::{ChangedBy, LoopOutline, MessageOrigin, ValueSource, VerdictStatus};
use sven_vocab::{CompactionStrategyUsed, ContextRewrite, FailureOrigin, FileVersion, OutputCut};

use crate::id::EntryId;

/// Content up to this many bytes is kept in the entry; longer content is
/// stored once by its digest and the entry refers to it (JNL-4).
pub const INLINE_LIMIT: usize = 16 * 1024;

/// Text an entry carries, or where it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "form", rename_all = "snake_case")]
pub enum Content {
    /// The text itself.
    Inline { text: String },
    /// Kept by content: the full SHA-256 of its bytes (lowercase hex), the
    /// same address the evidence store (`sven-chunks`) keeps a payload under.
    Stored { digest: String, bytes: u64 },
    /// A published artifact version, kept by whoever stores artifacts.
    Artifact {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
}

impl Content {
    /// Inline `text`.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Inline { text: text.into() }
    }
}

/// Whose words a message is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The person.
    User,
    /// The model.
    Assistant,
    /// A note of the runtime filed in the conversation (a stopped reply).
    Note,
    /// What the system hosting the conversation told it.
    Host,
    /// A message from another agent session of the same person.
    Peer,
    #[serde(other)]
    Unknown,
}

/// Where a step execution ran (RUN-8).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Environment {
    /// The environment's id, when a server named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The directory the step's tools were rooted in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_dir: Option<String>,
}

/// One repository a step execution read or wrote, with its commits (RUN-8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryUse {
    /// The repository's root.
    pub path: String,
    pub access: Access,
    /// HEAD when the step started, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_before: Option<String>,
    /// HEAD when the attempt ended, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_after: Option<String>,
}

/// One artifact version a step execution used as an input (SL-SPEC-002
/// ART-5): the version the run resolved for an input the step reads, named by
/// the id and digest the input carried.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactUse {
    /// The run's input that named the version.
    pub input: String,
    /// The version's id.
    pub version: String,
    /// `sha256:<hex>` of its bytes, as the run checked them.
    pub digest: String,
}

/// What a step did with a repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}

/// What a nested thread is (NST-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadWhat {
    /// A subagent's thread.
    Agent,
    /// The thread of a loop step that has a context of its own.
    Step,
}

/// How an attempt of a step execution ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttemptOutcome {
    Completed,
    Failed,
    /// The attempt is asked again.
    Retried,
    /// A person skipped the step.
    Skipped,
    #[serde(other)]
    Unknown,
}

/// How a run ended (RUN-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunConclusion {
    Completed,
    Failed,
    Cancelled,
    Superseded,
    /// A bound stopped it; it can be resumed from its checkpoint.
    Stopped,
    #[serde(other)]
    Unknown,
}

/// A record of a run (its trajectory, its audit log) that the server keeps
/// as a stored payload, named by the lowercase hex SHA-256 of the bytes it
/// holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    pub digest: String,
    /// The bytes the payload holds.
    pub bytes: u64,
    /// Only in entries of releases that cut a long record: the payload holds
    /// its first `kept_bytes` of `total_bytes`. A record is kept whole since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<RecordCut>,
}

/// How much of a record a payload kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordCut {
    pub total_bytes: u64,
    pub kept_bytes: u64,
}

/// Why a context segment ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum ContextCause {
    /// The history was compacted.
    Compaction {
        strategy: CompactionStrategyUsed,
        tokens_before: usize,
        tokens_after: usize,
        /// The tool round of the turn it happened in; 0 before the turn's
        /// first request, and in entries written before it was recorded.
        #[serde(default, skip_serializing_if = "is_zero_round")]
        round: u32,
    },
    /// A request did not extend the one before.
    Rewrite { rewrite: ContextRewrite },
    #[serde(other)]
    Unknown,
}

/// The state a command that changes a loop is made against, and the state
/// its accepted or refused entry names (PRO-4): the run, the revision, and
/// the step execution and attempt running. A field left out names nothing.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CommandState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// The item of a repeated step the step execution runs, when it runs one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// What kind of possible defect a diagnostic flag marks (DIA-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticKind {
    /// An error the session reported.
    Error,
    /// A stream lost events, so the record has a gap.
    EventsDropped,
    /// A refused command.
    Refused,
    /// The person asked for it to be reported.
    Reported,
    #[serde(other)]
    Unknown,
}

/// What an entry says happened. Serialized with its kind in `kind`; a kind
/// this release does not know reads as [`Body::Unknown`] and is skipped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Body {
    /// A message in the conversation.
    Message {
        role: Role,
        content: Content,
        /// The model's reasoning before the message, when it reasoned.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<Content>,
        /// What came with the words: an image or a sound, as its data URL,
        /// always stored by digest ([`Content::Stored`]), never inline. A
        /// message can be attachments alone, with empty `content`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Content>,
        /// Where the message came from when it is not a person's words: a
        /// prompt that a loop wrote (JRN-2). Absent in older entries.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<MessageOrigin>,
    },
    /// What a command wrote whose call has no result that holds it: it ran
    /// in the background, or was cut off. Written when the command ended.
    CommandOutput {
        call_id: String,
        tool: String,
        output: Content,
        /// The disk ran low: how much of it is kept, and why not the rest.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut: Option<OutputCut>,
    },
    /// The model asked for a tool call; the arguments as it wrote them.
    ToolCall {
        call_id: String,
        tool: String,
        arguments: Content,
    },
    /// A tool call finished.
    ToolResult {
        call_id: String,
        tool: String,
        is_error: bool,
        /// The tool's own output.
        output: Content,
        /// What the model was shown of it, where that differs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<Content>,
        /// The images it returned, each as its data URL, always stored by
        /// digest as a message's attachments are.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Content>,
        /// Files the result names, by handle.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts: Vec<String>,
        /// The tool cut its output before sven got it: how much it kept and
        /// where the rest was (CTX-1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut: Option<OutputCut>,
        /// The version of the file the output was read from (CTX-5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<FileVersion>,
        /// The tool said its failure is not the task's own (DIA-1): the
        /// journal flags it for diagnosis.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        failure: Option<FailureOrigin>,
        /// Typed objects the result names (`sven_vocab::entity`).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        entities: Vec<sven_vocab::EntityRef>,
    },
    /// A call waits for a person's approval.
    ApprovalAsked {
        call_id: String,
        tool: String,
        capability: String,
    },
    /// A person approved or refused a call.
    ApprovalAnswered {
        call_id: String,
        approved: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// The agent asked the person.
    QuestionAsked {
        id: String,
        questions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
    },
    /// The person (or nobody) answered.
    QuestionAnswered { id: String, answer: Content },
    /// A goal was set (replacing any before it).
    GoalSet { goal: Goal },
    /// The goal changed: its status, its check, a turn taken.
    GoalChanged {
        goal: Goal,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
    },
    /// The goal was dropped.
    GoalCleared {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal_id: Option<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
    },
    /// The goal is met: by its check, the agent's report, or a person's
    /// decision (`by`).
    GoalMet {
        goal: Goal,
        /// The person who decided it is met; absent when the goal's own
        /// rules did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
        /// The run whose step's goal it is, for the goal of a loop step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// That step.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<String>,
    },
    /// The agent cannot meet the goal.
    GoalGivenUp { goal: Goal, reason: String },
    /// A loop revision was accepted.
    LoopRevisionAccepted {
        loop_id: String,
        revision: u64,
        digest: String,
        /// The digest of the revision this one replaces, when there was one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_digest: Option<String>,
        /// Who made the change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<ChangedBy>,
        /// The edit operations that made it, in words, in order.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        operations: Vec<String>,
        /// The revision's bundle, kept by content (JNL-4).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bundle: Option<Content>,
        /// The plan as a pane lists it, so a surface needs no compiler.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outline: Option<LoopOutline>,
        /// The saved loop or template the plan was written from; its steps
        /// are protected (EDT-3).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
        /// The digest of the source's revision the plan was written from or
        /// saved as: the plan differs from its source when its own digest is
        /// another (SAV-1).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_digest: Option<String>,
    },
    /// A field of the loop got a value (FLD-13). `run` is absent for an
    /// input set before the start.
    LoopFilled {
        field: String,
        /// The value, or where it is kept when it is large.
        value: Content,
        source: ValueSource,
        /// The model's one line of where it found the value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        found_at: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        /// The step that set it, when a step did.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<String>,
    },
    /// The verdict of a step's attempt (VRD-1): the model's `done` with its
    /// evidence, or `blocked` with the obstacle and what it needs.
    LoopVerdict {
        run: String,
        step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        attempt: u64,
        status: VerdictStatus,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        evidence: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        obstacle: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        needs: String,
    },
    /// A run of a loop revision started (or resumed).
    RunStarted {
        run: String,
        plan_digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bundle_digest: Option<String>,
        input_digest: String,
    },
    /// A run continues a superseded run of an earlier revision (RUN-3):
    /// the tasks it carried over, by definition digest. Written after the
    /// new run's `run_started`.
    RunContinued {
        run: String,
        from_run: String,
        carried: Vec<sven_vocab::CarriedTask>,
    },
    /// A step execution (or one item of it) started.
    StepStarted {
        run: String,
        step: String,
        primitive: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        environment: Option<Environment>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repositories: Vec<RepositoryUse>,
        /// The artifact versions the step read as inputs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts_used: Vec<ArtifactUse>,
    },
    /// One attempt of a step execution ended.
    AttemptEnded {
        run: String,
        step: String,
        outcome: AttemptOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        repositories: Vec<RepositoryUse>,
        /// The artifact versions the step read as inputs.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts_used: Vec<ArtifactUse>,
    },
    /// A gate or verifier gave its verdict.
    GateVerdict {
        run: String,
        step: String,
        passed: bool,
        gate: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit_code: Option<i64>,
    },
    /// Other progress of a run, as the harness reports it.
    RunProgress { run: String, event: HarnessEvent },
    /// What the thread's requests are sent with beside its messages, whole.
    /// It is about the request of the reply before it and every later one,
    /// until the next such entry: written after the first reply, and again
    /// after a reply whose request was sent with something else.
    RequestContext {
        /// The model the request asked for.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        /// The system messages, in order.
        #[serde(default)]
        system: Vec<Content>,
        /// The tools offered, in order: a JSON array of `{name, description,
        /// parameters}`.
        tools: Content,
    },
    /// A context segment ended and the next one opened (CTX-2).
    ContextTransition {
        /// The segment that opens: segments of a thread are numbered from 1,
        /// and each transition opens the next.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        segment: Option<u32>,
        cause: ContextCause,
        /// What the next segment starts from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<Content>,
        /// The entries the summary stands for: the messages and tool results
        /// of the segment it closes, each still in the journal.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refs: Vec<EntryId>,
    },
    /// A file was published.
    ArtifactPublished {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<String>,
        path: String,
        digest: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    /// A command was accepted.
    CommandAccepted {
        request_id: String,
        command: String,
        /// The state the command left, for a command that changes a loop.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<CommandState>,
        /// What a command that answers with data says (a loop `save`: where
        /// it was kept; `library`: the saved loops), never conversation data.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
    },
    /// A command was refused.
    CommandRefused {
        request_id: String,
        command: String,
        reason: String,
        /// The state as it is, for a command that changes a loop: what a
        /// command refused as stale should have been made against.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        state: Option<CommandState>,
    },
    /// The person marked a file the conversation changed as reviewed
    /// (SL-SPEC-004 TUI-21): a note of theirs, not a decision; nothing is
    /// pushed, merged or committed by it.
    Reviewed {
        path: String,
        /// The SHA-256 of the file's bytes they reviewed, when known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    /// Something that can show a defect (DIA-1).
    DiagnosticFlag {
        flag: DiagnosticKind,
        detail: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        refs: Vec<EntryId>,
    },
    /// A run ended, or a bound stopped it.
    RunEnded {
        run: String,
        conclusion: RunConclusion,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        outcome: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        /// The run's ATIF trajectory, kept by the server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trajectory: Option<RunRecord>,
        /// The audit log of the run's episode, kept by the server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audit: Option<RunRecord>,
    },
    /// A thread was forked from another after one of its entries.
    ThreadForked {
        thread: String,
        from_thread: String,
        /// The last entry of `from_thread` the new thread keeps; `None`
        /// keeps none of it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<EntryId>,
    },
    /// A nested thread opened (SL-SPEC-014 NST-2): a thread of a separate
    /// agent's turns, written on the new thread as its first entry. The
    /// same entry opens a subagent's thread and the thread of a loop step
    /// that has a context of its own, so every nested thread is found one
    /// way. It names no state: a reader takes that from the entries it
    /// already has (the step's attempt ended, the call's result).
    ThreadOpened {
        thread: String,
        /// The thread it was opened from.
        parent: String,
        what: ThreadWhat,
        /// What opened it, as a person reads it: the subagent's task, or the
        /// step (and its item).
        opened_by: String,
        /// For a step: the run, the step, the item of a for-each and the
        /// attempt that opened it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attempt: Option<u64>,
        /// For a subagent: the tool call of its parent that started it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        call: Option<String>,
    },
    /// The conversation's settings after a change: the model it answers
    /// with and its mode, as they stand, and who changed them when a person
    /// did (SL-SPEC-004 JNL-19).
    SettingsChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// A turn ended: its answer is complete, or was stopped before it
    /// ended, with the words it had written by then (`partial`), which no
    /// filed reply holds. A client rebuilding from the journal knows from it
    /// that no more of the answer comes.
    TurnEnded {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stopped: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        partial: Option<Content>,
    },
    /// A kind a later release writes. Skipped by this one.
    #[serde(other)]
    Unknown,
}

impl Body {
    /// A message of `role` with inline `text`.
    #[must_use]
    pub fn message(role: Role, text: impl Into<String>) -> Self {
        Self::Message {
            role,
            content: Content::text(text),
            reasoning: None,
            attachments: Vec::new(),
            origin: None,
        }
    }

    /// The kind as it is spelled in `kind`.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Message { .. } => "message",
            Self::ToolCall { .. } => "tool_call",
            Self::RequestContext { .. } => "request_context",
            Self::ToolResult { .. } => "tool_result",
            Self::CommandOutput { .. } => "command_output",
            Self::ApprovalAsked { .. } => "approval_asked",
            Self::ApprovalAnswered { .. } => "approval_answered",
            Self::QuestionAsked { .. } => "question_asked",
            Self::QuestionAnswered { .. } => "question_answered",
            Self::GoalSet { .. } => "goal_set",
            Self::GoalChanged { .. } => "goal_changed",
            Self::GoalCleared { .. } => "goal_cleared",
            Self::GoalMet { .. } => "goal_met",
            Self::GoalGivenUp { .. } => "goal_given_up",
            Self::LoopRevisionAccepted { .. } => "loop_revision_accepted",
            Self::LoopFilled { .. } => "loop_filled",
            Self::LoopVerdict { .. } => "loop_verdict",
            Self::RunStarted { .. } => "run_started",
            Self::RunContinued { .. } => "run_continued",
            Self::StepStarted { .. } => "step_started",
            Self::AttemptEnded { .. } => "attempt_ended",
            Self::GateVerdict { .. } => "gate_verdict",
            Self::RunProgress { .. } => "run_progress",
            Self::ContextTransition { .. } => "context_transition",
            Self::ArtifactPublished { .. } => "artifact_published",
            Self::CommandAccepted { .. } => "command_accepted",
            Self::CommandRefused { .. } => "command_refused",
            Self::Reviewed { .. } => "reviewed",
            Self::DiagnosticFlag { .. } => "diagnostic_flag",
            Self::RunEnded { .. } => "run_ended",
            Self::ThreadForked { .. } => "thread_forked",
            Self::ThreadOpened { .. } => "thread_opened",
            Self::SettingsChanged { .. } => "settings_changed",
            Self::TurnEnded { .. } => "turn_ended",
            Self::Unknown => "unknown",
        }
    }

    /// Every content the body carries, attachments included.
    pub(crate) fn contents(&self) -> Vec<&Content> {
        match self {
            Self::Message {
                content,
                reasoning,
                attachments,
                ..
            } => std::iter::once(content)
                .chain(reasoning)
                .chain(attachments)
                .collect(),
            Self::ToolCall { arguments, .. } => vec![arguments],
            Self::CommandOutput { output, .. } => vec![output],
            Self::ToolResult {
                output,
                shown,
                images,
                ..
            } => std::iter::once(output).chain(shown).chain(images).collect(),
            Self::QuestionAnswered { answer, .. } => vec![answer],
            Self::LoopFilled { value, .. } => vec![value],
            Self::LoopRevisionAccepted { bundle, .. } => bundle.iter().collect(),
            Self::RequestContext { system, tools, .. } => {
                system.iter().chain(std::iter::once(tools)).collect()
            }
            Self::ContextTransition { summary, .. } => summary.iter().collect(),
            Self::TurnEnded { partial, .. } => partial.iter().collect(),
            _ => Vec::new(),
        }
    }

    /// The digest of every payload the body names: its stored contents, and
    /// the records of a run's end. What a host sends a server beside the
    /// entry.
    #[must_use]
    pub fn payloads(&self) -> Vec<&str> {
        let mut digests: Vec<&str> = self
            .contents()
            .into_iter()
            .filter_map(|content| match content {
                Content::Stored { digest, .. } => Some(digest.as_str()),
                _ => None,
            })
            .collect();
        if let Self::RunEnded {
            trajectory, audit, ..
        } = self
        {
            digests.extend(trajectory.iter().chain(audit).map(|r| r.digest.as_str()));
        }
        digests
    }

    /// Puts back the text of each stored content `read` gives (by digest
    /// and size), for a reader that shows the words: a content it does not
    /// give stays stored.
    pub fn inline_stored(&mut self, mut read: impl FnMut(&str, u64) -> Option<String>) {
        for content in self.contents_mut() {
            if let Content::Stored { digest, bytes } = content {
                if let Some(text) = read(digest, *bytes) {
                    *content = Content::Inline { text };
                }
            }
        }
    }

    /// Every content the body carries, for the store to move long text out
    /// (attachments are [`Self::attachments_mut`]).
    pub(crate) fn contents_mut(&mut self) -> Vec<&mut Content> {
        match self {
            Self::Message {
                content, reasoning, ..
            } => std::iter::once(content).chain(reasoning).collect(),
            Self::ToolCall { arguments, .. } => vec![arguments],
            Self::CommandOutput { output, .. } => vec![output],
            Self::ToolResult { output, shown, .. } => {
                std::iter::once(output).chain(shown).collect()
            }
            Self::QuestionAnswered { answer, .. } => vec![answer],
            Self::LoopFilled { value, .. } => vec![value],
            Self::LoopRevisionAccepted { bundle, .. } => bundle.iter_mut().collect(),
            Self::RequestContext { system, tools, .. } => {
                system.iter_mut().chain(std::iter::once(tools)).collect()
            }
            Self::ContextTransition { summary, .. } => summary.iter_mut().collect(),
            Self::TurnEnded { partial, .. } => partial.iter_mut().collect(),
            _ => Vec::new(),
        }
    }

    /// The attachments the body carries, which the store keeps by digest
    /// whatever their size.
    pub(crate) fn attachments_mut(&mut self) -> Vec<&mut Content> {
        match self {
            Self::Message { attachments, .. } => attachments.iter_mut().collect(),
            Self::ToolResult { images, .. } => images.iter_mut().collect(),
            _ => Vec::new(),
        }
    }
}

fn is_zero_round(round: &u32) -> bool {
    *round == 0
}
