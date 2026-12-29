//! The kernel event vocabulary.
//!
//! Events are the **only** thing that can move a machine forward. The LLM, the
//! tool executors, the human, and timers all speak to the kernel exclusively by
//! posting [`Event`]s; nothing reaches into the machine directly. Events record
//! *reality* (what already happened), never intent.
//!
//! # Concrete vs generic
//!
//! The kernel deliberately uses a **concrete-but-minimal** `Event` set rather than
//! making the kernel generic over an event type. Payloads that are inherently
//! domain-specific (the text of an LLM proposal, the shape of a tool
//! observation) are kept as [`serde_json::Value`] so the kernel stays fully
//! domain-agnostic while higher crates layer concrete typed payloads on top.
//! This keeps the dispatch engine monomorphic and the public API stable; a
//! fully generic `Event` was evaluated and rejected because it forces every
//! downstream type (`Reaction`, `AuditRecord`, the runtime queue) to carry an
//! extra type parameter for little benefit at this layer.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sven_vocab::verify::VerifierVerdict;
use sven_vocab::Notice;

use crate::capability::ToolCapability;
use crate::effect::EffectKind;
use crate::ids::{ApprovalId, QuestionId, TimerId, ToolCallId};

/// A single tool call proposed by the LLM in a `LlmTurnComplete` event.
///
/// The executor (which has registry access) annotates `capability` so machines
/// stay pure and domain-only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProposedToolCall {
    /// Call identifier assigned by the model (forwarded to `Effect::CallTool`).
    pub call_id: ToolCallId,
    /// Tool name the LLM suggested.
    pub name: String,
    /// Arguments as a JSON object.
    pub args: Value,
    /// Kernel capability bucket (annotated by `TurnExecutor`, not by the machine).
    pub capability: ToolCapability,
}

/// Everything the outside world can tell a machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// A human sent a chat/instruction message.
    UserMessage {
        /// Free-form user text.
        text: String,
    },
    /// The system hosting the session told the conversation something: a
    /// [`Notice`], which is not the person speaking. A machine that holds a
    /// conversation records it as such at rest (a turn already running
    /// ignores it: a message cannot be slipped between a tool call and its
    /// result) and starts a turn on it only when `start_turn` is set.
    Notice {
        /// What the host says.
        notice: Notice,
        /// The host wants the agent to answer it now.
        start_turn: bool,
    },
    /// A human attached an artifact (file, image, blob) referenced opaquely.
    UserProvidedArtifact {
        /// Opaque descriptor of the artifact (domain crates give it meaning).
        artifact: Value,
    },
    /// The human asked to cancel the in-flight work.
    UserCancelled,
    /// The human asked for the conversation to be compacted now: summarised
    /// into notes the rest of it stems from, whether or not the context is
    /// nearly full. A machine accepts it only at rest and refuses it, saying
    /// so, while a turn is running; it never waits for the turn. The kernel
    /// dispatches events one at a time, so a request posted while a model
    /// call is awaited is dispatched after that call's completion event: a
    /// surface that wants the refusal checks that it is idle first.
    CompactRequested,

    /// The LLM proposed a natural-language response to the user.
    LlmProposedResponse {
        /// Proposed assistant text.
        text: String,
    },
    /// The LLM proposed running a tool. The LLM only *proposes*; the HSM decides.
    LlmProposedToolCall {
        /// Tool name the LLM suggested.
        name: String,
        /// Proposed arguments.
        args: Value,
    },
    /// The LLM proposed a candidate plan / task decomposition.
    LlmProposedPlan {
        /// Structured plan payload.
        plan: Value,
    },
    /// The LLM returned a structured assessment (e.g. completeness, intent).
    LlmProposedAssessment {
        /// Structured assessment payload.
        assessment: Value,
    },
    /// The LLM failed to produce a usable proposal.
    LlmFailed {
        /// Human-readable error.
        error: String,
    },

    /// A single streaming LLM turn completed: the model produced text and/or
    /// proposed tool calls.
    ///
    /// Emitted by `TurnExecutor` after the stream ends.  The machine reads
    /// `tool_calls` to decide whether to emit `Effect::CallTool` effects
    /// (entering `RunningTools`) or to finalize with the `text` response (going
    /// to `Idle`).  Live text deltas have already been streamed via `UiEvent`s
    /// on the outward plane; `text` is the complete concatenation for the
    /// machine's logic.
    LlmTurnComplete {
        /// The conversation thread this turn belongs to (e.g. `"chat"`,
        /// `"discovery"`).
        thread: String,
        /// Complete assistant text, or empty string if the turn was tool-only.
        text: String,
        /// All tool calls proposed by the LLM, capability-annotated.
        tool_calls: Vec<ProposedToolCall>,
    },

    /// A state-scoped *deliberation* finished and produced a structured decision.
    ///
    /// Emitted by the deliberation executor after running the model↔tool agentic
    /// loop against a state's append-only conversation thread.  The HSM reads
    /// `decision` (validated against that state's schema) to choose its
    /// transition; the raw final JSON never reaches the observation plane.
    DeliberationComplete {
        /// The conversation thread id this decision belongs to (e.g. `intake`).
        thread: String,
        /// The structured decision payload (already parsed from the model JSON).
        decision: Value,
    },

    /// A tool invocation completed successfully.
    ToolSucceeded {
        /// Matches the [`ToolCallId`] of the originating `CallTool` effect.
        call_id: ToolCallId,
        /// Structured observation produced by the tool.
        observation: Value,
    },
    /// A tool invocation failed.
    ToolFailed {
        /// Matches the [`ToolCallId`] of the originating `CallTool` effect.
        call_id: ToolCallId,
        /// Human-readable error.
        error: String,
    },

    /// A tool call asked for tools to be offered to the model in full from
    /// now on (the discovery tool's `load`).
    ///
    /// Posted by the tool executor just before the call's own
    /// `ToolSucceeded`, so the continuation turn that follows sees the new
    /// set. The kernel applies it to [`crate::Context::active_tools`] ahead
    /// of the machine; a machine has nothing to do for it. Recording it as an
    /// event is what lets a replay rebuild the set. It grants nothing: a
    /// loaded tool is called, gated and audited like any other.
    ToolsActivated {
        /// The tools to add, in the order they were asked for. Names already
        /// loaded are ignored.
        names: Vec<String>,
        /// The position of the call that asked for them among the tool calls
        /// its executor was given, `0` when no call asked (a mention). Calls
        /// of one reply finish in any order; the tools they load are offered
        /// in the order of this number, after every tool offered in an
        /// earlier request
        /// ([`crate::Context::activate_tools_of_call`]).
        #[serde(default)]
        order: u64,
    },

    /// Skills, subagents or knowledge documents whose activation condition
    /// now holds: a file they cover was touched or named, or the session
    /// reached a mode or state they wait for.
    ///
    /// Posted by an executor, which is the only place that can see files and
    /// the catalog. The kernel applies it to
    /// [`crate::Context::active_instructions`] ahead of the machine; a machine
    /// has nothing to do for it. Recording it as an event is what lets a
    /// replay rebuild the set. It grants nothing: an activated instruction is
    /// only listed to the model, whose calls are gated as always.
    InstructionsActivated {
        /// The instruction ids to add (`skill:<command>`, `agent:<name>`,
        /// `knowledge:<file stem>`). Ids already active are ignored.
        ids: Vec<String>,
    },

    /// The permission gate requires approval before a tool call can proceed.
    ///
    /// Emitted by `run_effects` when a `CallTool` effect classifies as
    /// `NeedsApproval`.  The machine should transition to `AwaitingApproval`,
    /// emit `Effect::RequestHumanApproval`, and on `HumanApproved` re-emit the
    /// `CallTool` (which will then classify as `Allowed` because `ctx.grant`
    /// has been called).  On `HumanRejected` the machine synthesizes a
    /// `ToolFailed` result back into the agentic loop.
    ToolApprovalRequired {
        /// Matches the [`ToolCallId`] of the pending `CallTool` effect.
        call_id: ToolCallId,
        /// The capability bucket that needs approval.
        capability: ToolCapability,
        /// Human-readable description of the operation requesting approval.
        description: String,
    },

    /// A human approved a pending request.
    HumanApproved {
        /// Matches the [`ApprovalId`] of the originating approval request.
        approval_id: ApprovalId,
    },
    /// A human rejected a pending request.
    HumanRejected {
        /// Matches the [`ApprovalId`] of the originating approval request.
        approval_id: ApprovalId,
        /// Why it was refused, when whoever refused it said. The machine
        /// passes it on to the model as the reason the call did not run.
        #[serde(default)]
        reason: Option<String>,
    },

    /// A tool call cannot be resolved without asking a human, and the answer
    /// may not arrive for a while - the run must park rather than block.
    ///
    /// Emitted by an executor in place of `ToolSucceeded`/`ToolFailed` when a
    /// tool (e.g. `ask_question`) has no conclusive answer of its own. The
    /// machine removes `call_id` from its pending set (it will not produce a
    /// `ToolSucceeded`), records a [`crate::context::PendingQuestion`], and
    /// emits `Effect::RequestHumanAnswer`. Unlike tool approval, resolving
    /// this does **not** re-run anything: the answer *is* the tool result, so
    /// the executor that later posts `HumanAnswered` is responsible for
    /// appending it as the tool-result message before posting the event -
    /// the machine only resumes the loop.
    QuestionAsked {
        /// Matches the [`ToolCallId`] of the pending `CallTool` effect.
        call_id: ToolCallId,
        /// The id the conversation knows the call by; see
        /// [`crate::context::PendingQuestion::call_ref`].
        #[serde(default)]
        call_ref: String,
        /// The question text shown to the human.
        prompt: String,
        /// Offered choices, if any (empty for a free-form question).
        options: Vec<String>,
    },
    /// A human answered a previously parked question.
    HumanAnswered {
        /// Matches the [`QuestionId`] of the originating `QuestionAsked`.
        question_id: QuestionId,
        /// The human's answer, already appended to the thread as this call's
        /// tool-result message by whoever posts this event.
        answer: String,
    },

    /// A scheduled timer elapsed.
    Timeout {
        /// Matches the [`TimerId`] of the originating `ScheduleTimeout` effect.
        timer_id: TimerId,
    },

    /// An `Effect::Verify` finished evaluating.
    ///
    /// The *only* way a verdict reaches a machine - see `Effect::Verify`'s
    /// doc. Carries no correlating id: today at most one verification is ever
    /// in flight per machine instance (the verified-task machine's
    /// `Verifying` state), so there is nothing to correlate against yet. A
    /// second concurrent consumer would need one added, not assumed.
    VerificationComplete {
        /// What the verifier concluded.
        verdict: VerifierVerdict,
    },

    /// An effect the machine emitted was not carried out: the permission gate
    /// refused it, or no executor handles it.
    ///
    /// Emitted only for effects that have no more specific failure event - a
    /// refused or undeliverable `CallLlm` answers with [`Event::LlmFailed`] and
    /// a `CallTool` with [`Event::ToolFailed`], because those are what a
    /// machine waiting on them already handles. A machine must leave any state
    /// that waits on the answer of an effect of this `kind`; otherwise it would
    /// wait forever.
    EffectFailed {
        /// Which kind of effect failed.
        kind: EffectKind,
        /// Human-readable reason.
        error: String,
    },

    /// A person asked something of the session's standing goal (set, pause,
    /// resume, clear, its check, or a kept goal put back). A machine without
    /// goals ignores it.
    Goal {
        /// What was asked.
        command: sven_vocab::goal::GoalCommand,
        /// The person waits for an answer to it: the surface sent it at rest
        /// and shows it as an answer of its own, which the machine ends. A
        /// command sent while an answer was open only changes what follows,
        /// and never starts work: the answer it would run in may already be
        /// over when it is dispatched (`formal/tla/Goal.tla`).
        awaits_answer: bool,
    },

    /// A kernel-internal event (lifecycle signals + composition signals).
    Internal(InternalEvent),
}

/// Kernel-internal signals.
///
/// [`Entry`](InternalEvent::Entry), [`Exit`](InternalEvent::Exit) and
/// [`Init`](InternalEvent::Init) are the **reserved framework signals** of the
/// HSM algorithm (UML's entry/exit/initial pseudostate). They are dispatched to
/// a *single* state handler (never propagated to a superstate) by the engine.
/// The remaining variants are genuine domain-internal events that flow through
/// the normal hierarchical dispatch like any other event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum InternalEvent {
    /// Reserved: a state is being entered. Handlers may emit effects but must
    /// never request a transition (enforced by a `debug_assert!` in the engine).
    Entry,
    /// Reserved: a state is being exited. Same no-transition rule as `Entry`.
    Exit,
    /// Reserved: fire a composite state's initial transition.
    Init,
    /// A child submachine reached its terminal/Done state.
    SubmachineCompleted {
        /// The machine instance that completed (as a UUID string for serde).
        machine: String,
        /// Result payload the child produced for the parent to consume.
        ///
        /// Carries the child's summary / decision so the parent can enrich its
        /// own thread (append-only).  Defaults to `Null` for children that do
        /// not produce a structured result.
        #[serde(default)]
        result: Value,
    },
    /// A generic, domain-defined internal signal carrying an opaque payload.
    Custom {
        /// Signal name.
        name: String,
        /// Opaque payload.
        payload: Value,
    },
}

/// The prefix of a failed model turn's error when the model's context was
/// exhausted (`context_exhausted: ...`).
pub const CONTEXT_EXHAUSTED: &str = "context_exhausted";

/// The prefix of a failed model turn's error when the failure is the kind that
/// may not happen again (a dropped connection, a busy server). Surfaces read it
/// from the reported error (`SessionEvent::Error`), so it is part of what a
/// host sends its server.
pub const TRANSIENT: &str = "transient";

/// The name of the [`InternalEvent::Custom`] the turn executor sends when it
/// has answered an [`Effect::CompactContext`] (compacted the conversation, or
/// found nothing to compact), so the machine that asked leaves the state in
/// which it waited.
///
/// [`Effect::CompactContext`]: crate::effect::Effect::CompactContext
pub const COMPACTION_FINISHED: &str = "context.compaction_finished";

/// The name of the [`InternalEvent::Custom`] a turn executor sends, just
/// before the turn's completion, when the provider cut the reply off at its
/// output-token limit.
pub const TURN_TRUNCATED: &str = "turn.truncated";

/// The name of the [`InternalEvent::Custom`] a turn executor sends, just
/// before the `UserCancelled` that ends the turn, when a watchdog (not a
/// person) cut the turn short. Its payload is the reason as text, so a
/// machine that can tell the two apart does not report a user cancel.
pub const TURN_WATCHDOG: &str = "turn.watchdog";

impl Event {
    /// The reserved state-entry signal.
    #[must_use]
    pub fn entry() -> Self {
        Event::Internal(InternalEvent::Entry)
    }

    /// The reserved state-exit signal.
    #[must_use]
    pub fn exit() -> Self {
        Event::Internal(InternalEvent::Exit)
    }

    /// The reserved composite-initial-transition signal.
    #[must_use]
    pub fn init() -> Self {
        Event::Internal(InternalEvent::Init)
    }

    /// Convenience constructor for a user message.
    #[must_use]
    pub fn user_message(text: impl Into<String>) -> Self {
        Event::UserMessage { text: text.into() }
    }

    /// Convenience constructor for a timeout event.
    #[must_use]
    pub fn timeout(timer_id: TimerId) -> Self {
        Event::Timeout { timer_id }
    }

    /// `true` for the reserved lifecycle signals (entry/exit/init). The engine
    /// dispatches these directly to one handler and never walks the superstate
    /// chain for them.
    #[must_use]
    pub fn is_lifecycle(&self) -> bool {
        matches!(
            self,
            Event::Internal(InternalEvent::Entry | InternalEvent::Exit | InternalEvent::Init)
        )
    }

    /// The payload-free classification of this event, used for coverage and
    /// continuation logic.
    #[must_use]
    pub fn kind(&self) -> EventKind {
        match self {
            Event::UserMessage { .. } => EventKind::UserMessage,
            Event::Notice { .. } => EventKind::Notice,
            Event::UserProvidedArtifact { .. } => EventKind::UserProvidedArtifact,
            Event::UserCancelled => EventKind::UserCancelled,
            Event::CompactRequested => EventKind::CompactRequested,
            Event::LlmProposedResponse { .. } => EventKind::LlmProposedResponse,
            Event::LlmProposedToolCall { .. } => EventKind::LlmProposedToolCall,
            Event::LlmProposedPlan { .. } => EventKind::LlmProposedPlan,
            Event::LlmProposedAssessment { .. } => EventKind::LlmProposedAssessment,
            Event::LlmFailed { .. } => EventKind::LlmFailed,
            Event::LlmTurnComplete { .. } => EventKind::LlmTurnComplete,
            Event::DeliberationComplete { .. } => EventKind::DeliberationComplete,
            Event::ToolSucceeded { .. } => EventKind::ToolSucceeded,
            Event::ToolFailed { .. } => EventKind::ToolFailed,
            Event::ToolsActivated { .. } => EventKind::ToolsActivated,
            Event::InstructionsActivated { .. } => EventKind::InstructionsActivated,
            Event::ToolApprovalRequired { .. } => EventKind::ToolApprovalRequired,
            Event::HumanApproved { .. } => EventKind::HumanApproved,
            Event::HumanRejected { .. } => EventKind::HumanRejected,
            Event::QuestionAsked { .. } => EventKind::QuestionAsked,
            Event::HumanAnswered { .. } => EventKind::HumanAnswered,
            Event::Timeout { .. } => EventKind::Timeout,
            Event::VerificationComplete { .. } => EventKind::VerificationComplete,
            Event::EffectFailed { .. } => EventKind::EffectFailed,
            Event::Goal { .. } => EventKind::Goal,
            Event::Internal(InternalEvent::Entry) => EventKind::Entry,
            Event::Internal(InternalEvent::Exit) => EventKind::Exit,
            Event::Internal(InternalEvent::Init) => EventKind::Init,
            Event::Internal(InternalEvent::SubmachineCompleted { .. }) => {
                EventKind::SubmachineCompleted
            }
            Event::Internal(InternalEvent::Custom { .. }) => EventKind::Custom,
        }
    }
}

/// Payload-free discriminant of [`Event`].
///
/// Used by continuation logic ("resume after the next answer-shaped event") and
/// by transition-coverage assertions in tests, where comparing the variant
/// without its payload is exactly what is wanted.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum EventKind {
    /// See [`Event::UserMessage`].
    UserMessage,
    /// See [`Event::Notice`].
    Notice,
    /// See [`Event::UserProvidedArtifact`].
    UserProvidedArtifact,
    /// See [`Event::UserCancelled`].
    UserCancelled,
    /// See [`Event::CompactRequested`].
    CompactRequested,
    /// See [`Event::LlmProposedResponse`].
    LlmProposedResponse,
    /// See [`Event::LlmProposedToolCall`].
    LlmProposedToolCall,
    /// See [`Event::LlmProposedPlan`].
    LlmProposedPlan,
    /// See [`Event::LlmProposedAssessment`].
    LlmProposedAssessment,
    /// See [`Event::LlmFailed`].
    LlmFailed,
    /// See [`Event::LlmTurnComplete`].
    LlmTurnComplete,
    /// See [`Event::DeliberationComplete`].
    DeliberationComplete,
    /// See [`Event::ToolSucceeded`].
    ToolSucceeded,
    /// See [`Event::ToolFailed`].
    ToolFailed,
    /// See [`Event::ToolsActivated`].
    ToolsActivated,
    /// See [`Event::InstructionsActivated`].
    InstructionsActivated,
    /// See [`Event::ToolApprovalRequired`].
    ToolApprovalRequired,
    /// See [`Event::HumanApproved`].
    HumanApproved,
    /// See [`Event::HumanRejected`].
    HumanRejected,
    /// See [`Event::QuestionAsked`].
    QuestionAsked,
    /// See [`Event::HumanAnswered`].
    HumanAnswered,
    /// See [`Event::Timeout`].
    Timeout,
    /// See [`Event::VerificationComplete`].
    VerificationComplete,
    /// See [`Event::EffectFailed`].
    EffectFailed,
    /// See [`Event::Goal`].
    Goal,
    /// Reserved entry signal.
    Entry,
    /// Reserved exit signal.
    Exit,
    /// Reserved init signal.
    Init,
    /// See [`InternalEvent::SubmachineCompleted`].
    SubmachineCompleted,
    /// See [`InternalEvent::Custom`].
    Custom,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lifecycle_signals_are_flagged() {
        assert!(Event::entry().is_lifecycle());
        assert!(Event::exit().is_lifecycle());
        assert!(Event::init().is_lifecycle());
        assert!(!Event::user_message("hi").is_lifecycle());
        assert!(!Event::UserCancelled.is_lifecycle());
    }

    #[test]
    fn kind_is_payload_free() {
        assert_eq!(Event::user_message("a").kind(), EventKind::UserMessage);
        assert_eq!(Event::user_message("b").kind(), EventKind::UserMessage);
    }
}
