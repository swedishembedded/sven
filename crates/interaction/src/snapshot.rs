// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements consistent views of agent work for its
// clients. If your team needs expertise in deriving interface state from an
// event-sourced record then you can procure our services by sending an
// email to info@swedishembedded.com.
//! The snapshot of one conversation: everything a surface draws, as plain
//! data. Every collection is keyed by an identity from the record (an
//! answer, a call, a run, a step execution and attempt), never by a name or
//! a text, so two equal names or texts are never confused (SL-SPEC-004 IM-3).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sven_journal::Content;
pub use sven_journal::{Role, VersionCause};
use sven_vocab::loop_plan::{ChangedBy, LoopOutline, MessageOrigin, ValueSource, VerdictStatus};

/// How far a message has arrived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageState {
    /// Words are still arriving.
    Streaming,
    /// Every part is complete.
    Complete,
    /// The answer was stopped before it ended.
    Stopped,
}

/// One message of the conversation: a person's words, or a whole answer
/// with every reply and tool call in it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// Stable within the snapshot: `answer:<id>:<role>` for a message of an
    /// answer, `entry:<seq>` for one the record names only by its entry.
    pub key: String,
    pub role: Role,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// The first journal entry of the message, once one is recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<u64>,
    /// That entry's id in the journal (`<conversation>#<seq>`, the form
    /// `sven_journal::EntryId` spells): what a surface names to edit,
    /// regenerate or fork from the message. Absent until an entry is
    /// recorded, and for a model fed from frames alone, which does not know
    /// the conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry_id: Option<String>,
    pub state: MessageState,
    pub parts: Vec<Part>,
    /// How many images or sounds came with it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attachments: usize,
    /// What came with it, one per attachment, as the record keeps it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<Attachment>,
    /// What the answer's model requests used and cost, summed; known from
    /// the live frames the model has seen (the journal holds no usage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Where it came from when it is not a person's words: a loop's prompt,
    /// which a surface draws as a step line (JRN-4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<MessageOrigin>,
    /// Where the conversation diverged at this message (ADR 0013): every
    /// version that started here, in the order they began, with the first
    /// entry of each, why it began and which one is shown (the latest).
    /// Empty for a message that no edit, rerun or retry replaced.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<VersionView>,
}

/// One version of the conversation from a message on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionView {
    /// The first journal entry of the version's first message.
    pub entry: u64,
    /// Why the version began; absent for the version the conversation
    /// started with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<VersionCause>,
    /// Whether this is the version the snapshot shows.
    pub chosen: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Message {
    /// The message's text: its text parts, joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|p| match p {
                Part::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

/// An image or a sound that came with a message or a tool result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// The data URL it is, inline, or where the record keeps it (always by
    /// digest for what the journal recorded).
    pub content: Content,
    /// Its media type (`image/png`) when the content names it: an inline
    /// data URL does; one kept by digest does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_type: Option<String>,
}

impl Attachment {
    /// An attachment of `content`, its media type read from the data URL
    /// when the content is one.
    #[must_use]
    pub fn of(content: &Content) -> Self {
        let media_type = match content {
            Content::Inline { text } => text
                .strip_prefix("data:")
                .and_then(|rest| rest.split([';', ',']).next())
                .filter(|t| !t.is_empty())
                .map(str::to_string),
            _ => None,
        };
        Self {
            content: content.clone(),
            media_type,
        }
    }
}

/// What model requests used and cost: tokens, and dollars when the provider
/// reports them. Counters the provider did not report are zero.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    #[serde(default)]
    pub cache_read: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// A tool call in words, as every surface shows it: what it did, its
/// one-line title, its category and what the model said it is for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDescription {
    /// The tool's name as words ("Read file").
    pub action: String,
    /// The tool's one-line summary of the arguments; a command shows itself.
    pub title: String,
    /// `file`, `shell`, `search`, `web` or `system`.
    pub category: String,
    /// The few words the model gave the call (`sven_vocab::intent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
}

/// One part of a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    /// The text of one reply.
    Text {
        reply: u32,
        text: String,
        complete: bool,
    },
    /// The reasoning of one reply.
    Reasoning {
        reply: u32,
        text: String,
        complete: bool,
    },
    /// One tool call.
    Tool(ToolCall),
    /// A recoverable error the session reported. A text that begins with
    /// `transient: ` is a failed model request that is asked again; the
    /// surface decides whether to keep showing it once the model answers.
    Error {
        text: String,
        /// Only a live frame has shown it so far; the journal's entry for
        /// it replaces the mark. The error of an answer in flight.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        live: bool,
    },
    /// The context was compacted: the tokens it held before and after, and
    /// the notes the conversation continues from, when there are any.
    Compaction {
        tokens_before: usize,
        tokens_after: usize,
        strategy: sven_vocab::CompactionStrategyUsed,
        /// The tool round of the turn it happened in, 0 before the first.
        #[serde(default)]
        round: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// A tool call that waited for a person's approval, and what became of
    /// it. Decided in place: the card that asked is the card that shows the
    /// decision.
    Approval {
        call_id: String,
        tool: String,
        /// What the call needs; empty when the record shows only the
        /// decision.
        capability: String,
        state: ApprovalState,
        /// The person who decided, when the record names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// A question the agent asked the person, and the answer once given.
    Question {
        id: String,
        questions: Vec<String>,
        /// The page the question asks the person to open, when it does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<String>,
        state: QuestionState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        answer: Option<String>,
    },
    /// The conversation's goal was set, changed, cleared, met or given up,
    /// as it stood then. A loop step's goal is the step's, not a card.
    Goal {
        event: GoalEvent,
        /// The goal then; none when it was cleared.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        goal: Option<GoalView>,
        /// What the record says of the change: the note, or the reason the
        /// goal was given up.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// The agent's task list as it stood then.
    Todos { items: Vec<sven_vocab::TodoItem> },
    /// Work delegated to another agent, and how it ended.
    Delegated {
        to: String,
        task: String,
        duration_ms: u64,
        /// `completed`, `failed` or `partial`.
        status: String,
        preview: String,
    },
}

/// Where an approval card stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Asked,
    Approved,
    Refused,
}

/// Where a question card stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionState {
    Asked,
    Answered,
}

/// What happened to the goal at a goal card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalEvent {
    Set,
    Changed,
    Cleared,
    Met,
    GivenUp,
}

/// A tool call and what became of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    pub call_id: String,
    pub tool: String,
    pub reply: u32,
    pub arguments: String,
    /// The call in words, once its arguments are known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Box<ToolDescription>>,
    pub status: ToolStatus,
    /// When the call was started, in milliseconds since the Unix epoch: the
    /// time of its journal entry, else of its live frame, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    /// How long the call took, once it finished and both times are known:
    /// from the call's entry (written when the reply was filed) to its
    /// result's, else between its two live frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The latest progress the running tool reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// The pictures the result returned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<Attachment>,
    /// Typed objects the result names (ENT-1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entities: Vec<sven_vocab::EntityRef>,
    /// The step execution that ran in the conversation when the call
    /// started: what a surface joins a step's changed files by
    /// (SL-SPEC-012 SEL-3). None outside a run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<StepKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Succeeded,
    Failed,
}

/// A delegated agent of the session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub label: String,
    pub state: AgentState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Running,
    Done,
    Failed,
}

/// The goal of the conversation's main agent, as it last stood.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalView {
    pub objective: String,
    /// `active`, `met`, `given_up`, ...: the goal's own status words.
    pub status: String,
    /// The person who set or last changed it, when a person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// Met by a person's decision, not by its check (SL-SPEC-004 P-12).
    #[serde(default)]
    pub met_by_person: bool,
}

/// One step execution of a run, by its identity: the step, the item of a
/// repeated step, and the attempt.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct StepKey {
    pub run: String,
    pub step: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub attempt: u64,
}

/// What became of a step execution's attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepStatus {
    Running,
    Completed,
    Failed,
    Retried,
    /// The step's own verdict says it cannot go on without a person.
    Blocked,
    /// A person skipped it.
    Skipped,
}

/// The verdict of a step's attempt (VRD-1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerdictView {
    pub status: VerdictStatus,
    /// The evidence of `done`, or the obstacle of `blocked`.
    pub text: String,
    /// What a blocked step needs from a person.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub needs: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepView {
    pub key: StepKey,
    pub primitive: String,
    pub status: StepStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The goal of the step's agent, as it last stood.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalView>,
    /// The verdict the attempt ended with, once it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<VerdictView>,
    /// The journal entry that started the execution: orders executions
    /// across runs and against other entries (a stale mark that was kept).
    #[serde(default)]
    pub seq: u64,
    /// When it started, in milliseconds, when the record says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    /// How long the attempt took, once it ended: what the record says, else
    /// the time between its two entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// For a check's execution: whether the check passed, once it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
}

/// How a run stands: its lifecycle and, once ended, its conclusion
/// (SL-SPEC-004 7.3: independent dimensions, not one enumeration).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    Running,
    Paused,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conclusion {
    Completed,
    Failed,
    Cancelled,
    Superseded,
    Stopped,
}

/// One run of a loop revision in the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunView {
    pub run: String,
    pub plan_digest: String,
    pub lifecycle: Lifecycle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conclusion: Option<Conclusion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The run it continues, when it continues a superseded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<String>,
    /// The run that continues it, once one does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continued_by: Option<String>,
    /// How many tasks the continuation carried over from `continues`.
    #[serde(default)]
    pub carried: usize,
    /// When it started and ended, in milliseconds, when the record says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    /// Every step execution, in the order they started.
    pub steps: Vec<StepView>,
}

impl ToolCall {
    /// The arguments the call ran with, of the text it recorded; null when
    /// they are kept elsewhere or cannot be read.
    #[must_use]
    pub fn arguments_value(&self) -> serde_json::Value {
        if self.arguments.is_empty() {
            return serde_json::Value::Null;
        }
        sven_vocab::reply::read_arguments(&self.arguments).unwrap_or(serde_json::Value::Null)
    }
}

impl RunView {
    /// The step execution that runs now: the latest one still running.
    #[must_use]
    pub fn current(&self) -> Option<&StepView> {
        self.steps
            .iter()
            .rev()
            .find(|s| s.status == StepStatus::Running)
    }
}

/// Something that waits for a person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Attention {
    /// A tool call waits for approval.
    Approval {
        call_id: String,
        tool: String,
        capability: String,
    },
    /// The agent asked the person.
    Question { id: String, questions: Vec<String> },
    /// A run waits at a person gate.
    Gate {
        run: String,
        step: String,
        gate: String,
        instructions: String,
        evidence: Vec<String>,
        /// The role that decides, when the gate names one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<String>,
        /// What is reviewed, when the gate names it (a review).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subject: Option<sven_vocab::ReviewSubject>,
    },
    /// A task with an outside effect was interrupted: did it happen?
    Uncertain {
        run: String,
        step: String,
        task: String,
    },
}

impl Attention {
    /// A stable id for the item, the same in every surface.
    #[must_use]
    pub fn id(&self) -> String {
        match self {
            Self::Approval { call_id, .. } => format!("approval:{call_id}"),
            Self::Question { id, .. } => format!("question:{id}"),
            Self::Gate { run, gate, .. } => format!("gate:{run}:{gate}"),
            Self::Uncertain { run, task, .. } => format!("uncertain:{run}:{task}"),
        }
    }
}

/// A published file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactView {
    pub path: String,
    pub digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
}

/// The revision that last changed a step of the plan, and who made it
/// (PAN-12 "by you", PAN-15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepChange {
    pub by: ChangedBy,
    pub revision: u64,
}

/// The plan the conversation holds, as the last accepted revision left it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanView {
    pub loop_id: String,
    pub revision: u64,
    pub digest: String,
    /// Who made the last change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ChangedBy>,
    /// How many runs the conversation had when the revision was accepted: a
    /// run that ended before it belongs to an earlier plan.
    #[serde(default)]
    pub runs_at_accept: usize,
    /// The plan's outline; none when the host wrote no outline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<LoopOutline>,
    /// The revision's document, when the record holds its text: what a copy
    /// as YAML is made from (SAV-6).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle: Option<String>,
    /// The answer in which the revision was accepted: a revision of the
    /// answer that is still being written is the model building the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// The saved loop or template the plan was written from or saved as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The digest of the source's revision the plan matched when it was
    /// written from or saved as it (SAV-1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_digest: Option<String>,
    /// Who last changed each step, by the step's name, and in which revision.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub step_changes: BTreeMap<String, StepChange>,
}

/// A value a field of the plan holds, and where it came from (FLD-13).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FillView {
    /// The value as the journal holds it; long values are shown cut.
    pub value: String,
    /// The record keeps the value elsewhere: `value` is a placeholder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub kept: bool,
    pub source: ValueSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_at: Option<String>,
}

/// The conversation's settings, as they last stood.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// The surface's connection to where the conversation runs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    #[default]
    Connected,
    Reconnecting,
    Offline,
}

/// Where a command a surface sent stands (SL-SPEC-004 7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Pending,
    /// The surface does not know whether it arrived; it asks before it sends
    /// another (CMD-3).
    Unknown,
    Accepted,
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandView {
    pub request_id: String,
    pub command: String,
    pub status: CommandStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// What the session is doing now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// An answer is being written.
    pub working: bool,
    /// The answer being written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_id: Option<String>,
    /// What the session does in this moment, in words: the running tool's
    /// name, "Thinking", "Writing".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
}

/// Where a nested thread's work stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadState {
    Running,
    Done,
    Failed,
}

/// A thread of a separate agent's turns: a loop step that has a context of
/// its own, or a subagent (SL-SPEC-014 NST-2, NST-5). A surface shows it as
/// one folded card where it was opened, and opens it as the thread's own
/// snapshot ([`crate::Model::new`] with the thread's name).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NestedThread {
    pub thread: String,
    /// The thread it was opened from.
    pub parent: String,
    pub what: sven_journal::ThreadWhat,
    /// What opened it, as the entry says: the card's title.
    pub title: String,
    /// For a step: the run, the step, the item of a for-each and the
    /// attempt that opened it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u64>,
    /// For a subagent: the tool call that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// How many messages the shown thread held when this one opened: the
    /// card is placed after them. Only for a thread opened from the thread
    /// shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_message: Option<usize>,
    pub state: ThreadState,
    pub tool_calls: u32,
    /// When the thread opened and when it last wrote, in milliseconds. Not
    /// known for a thread derived from live frames.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at_ms: Option<u64>,
    /// The last line the agent said on it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_line: Option<String>,
}

/// The snapshot of one conversation thread.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// The conversation the entries applied belong to; absent until one is
    /// applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// The thread shown.
    pub thread: String,
    /// The last journal entry applied.
    pub seq: u64,
    pub messages: Vec<Message>,
    pub agents: BTreeMap<String, Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<GoalView>,
    pub runs: Vec<RunView>,
    /// Every nested thread of the conversation, in the order they were
    /// opened (NST-2). The thread shown has none of their entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threads: Vec<NestedThread>,
    /// The plan the conversation holds, when it holds one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanView>,
    /// The value of each field that has one, by the field's name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fills: BTreeMap<String, FillView>,
    /// The steps whose stale mark a person left (RER-2 "Leave it"), by the
    /// step's name, with the entry that recorded it: the mark returns when a
    /// step the step reads runs after that entry.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept_stale: BTreeMap<String, u64>,
    /// The surface is still reading the journal (the loop pane shows
    /// "Loading the plan" instead of nothing).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loading: bool,
    pub attention: Vec<Attention>,
    pub artifacts: Vec<ArtifactView>,
    pub settings: Settings,
    pub connection: Connection,
    pub commands: BTreeMap<String, CommandView>,
    pub activity: Activity,
    /// The agent's own task list, as it last stood: (text, done).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<(String, bool)>,
    /// Files the person marked reviewed, each with how many changes the
    /// conversation had made to it then (`changes::changed_files`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub reviewed: BTreeMap<String, usize>,
    /// Frames were lost (a gap, or the relay dropped some): the surface reads
    /// the entries again (SL-SPEC-004 JNL-18).
    #[serde(default)]
    pub stale: bool,
}

impl Snapshot {
    /// The run in the conversation that has not ended, the latest first.
    #[must_use]
    pub fn active_run(&self) -> Option<&RunView> {
        self.runs
            .iter()
            .rev()
            .find(|r| r.lifecycle != Lifecycle::Ended)
    }

    /// The step execution that runs now in the conversation, if any.
    #[must_use]
    pub fn running_step(&self) -> Option<&StepKey> {
        self.active_run().and_then(RunView::current).map(|s| &s.key)
    }

    /// The step execution named by `key`.
    #[must_use]
    pub fn step(&self, key: &StepKey) -> Option<&StepView> {
        self.runs
            .iter()
            .find(|r| r.run == key.run)
            .and_then(|r| r.steps.iter().find(|s| &s.key == key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_that_ran_despite_closing_marks_shows_its_arguments() {
        let read = |arguments: &str| {
            serde_json::from_value::<ToolCall>(serde_json::json!({
                "call_id": "c1", "tool": "write_file", "reply": 0,
                "arguments": arguments, "status": "succeeded",
            }))
            .expect("a call")
            .arguments_value()
        };
        assert_eq!(
            read(r#"{"path": "a.txt"}</tool_call>"#),
            serde_json::json!({ "path": "a.txt" })
        );
        assert!(read("").is_null());
        assert!(read(r#"["path"]"#).is_null());
    }
}
