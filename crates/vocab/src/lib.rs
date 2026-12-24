// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Shared tool-call vocabulary.
//!
//! [`ToolCall`], [`ToolOutput`]/[`ToolOutputPart`], [`ToolSchema`], and
//! [`OutputCategory`] are pure data types with no behavior - no execution,
//! no registry, no permission policy. They exist here, below
//! `sven-tool-api`, so that crates which only need to *name* a tool call or
//! its result (a wire protocol, a control protocol) don't have to depend on
//! the tool trait crate to do it. `sven-tool-api` re-exports them.
//!
//! [`SessionEvent`] is the unified session-event stream (re-exported as
//! `sven_machines::AgentEvent` and `sven_hsm::UiEvent`) and its payload types
//! ([`AgentMode`], [`TodoItem`], [`SubagentUpdate`],
//! [`PeerInfo`], [`CompactionStrategyUsed`]) live here for the same reason.
//!
//! [`provenance`] holds the origin vocabulary a resolving tool attaches to its
//! result ([`FactSource`] and friends) - here, because
//! the tools that attach it are siblings that cannot depend on one another.
//! See the module's own docs.

use serde_json::Value;

mod artifact;
mod conclusion;
pub mod cost;
pub mod data_url;
pub mod goal;
pub mod harness;
pub mod intent;
pub mod ledger;
mod link;
pub mod message;
mod mode;
pub mod notice;
pub mod provenance;
pub mod reply;
pub mod request;
mod result_record;
pub mod sampling;
pub mod served;
pub mod served_prompt;
pub mod subagents;
mod todo;
mod tool_image;
pub mod trace;
pub mod turn;
pub mod verify;
pub mod wait;

pub use artifact::{
    ArtifactRef, ShownArtifacts, MAX_ARTIFACTS, MAX_ARTIFACT_MIME_BYTES, MAX_ARTIFACT_NAME_BYTES,
    MAX_ARTIFACT_URI_BYTES, TOO_MANY_ARTIFACTS_NOTE,
};
pub use cost::Amount;
pub use harness::{
    CarriedTask, GoalControl, HarnessEvent, PersonAnswer, PersonVerdict, PublishedFile, Resolution,
    GOAL_CONTROL_SIGNAL, PERSON_ANSWER_SIGNAL, RESOLVE_SIGNAL, SUPERSEDE_SIGNAL, UNCERTAIN_SIGNAL,
};
pub use ledger::{
    ContextBlock, ContextRecovery, ContextView, DecisionInference, DecisionTraceRecord,
    DemotionRecord, LedgerSummary, ReportedUsage, RequestBreakdown, ToolActivity,
    STEP_DECISIONS_EXTRA_KEY, STEP_METRICS_EXTRA_KEY,
};
pub use result_record::{FailureOrigin, FileVersion, OutputCut, ResultRecord};
pub use tool_image::{ShownImages, ToolImage, MAX_IMAGES, MAX_IMAGE_BASE64_BYTES};

pub use conclusion::announces_unfinished_work;
pub use data_url::{DataUrl, DataUrlError};
pub use link::{LinkToOpen, LINK_ACCEPT, LINK_DECLINE};
pub use mode::{AgentMode, UnknownMode};
pub use notice::{Notice, NoticeError, NoticeFrom};
pub use reply::{ArgError, ContextRewrite, ReplyFinish, SampledCall, SampledReply};
pub use request::{RequestFold, RequestRecord, Sampled, SamplerSupport, MAX_SAMPLER_SUPPORT};
pub use sampling::{SamplingControl, SamplingControls};
pub use served::{
    context_budget_text, describe_adapter, served_model_changed_text, AdapterRef, ContextBudget,
    LogprobKind, PolicyLineage, ServedHistory, ServedIdentity,
};
pub use todo::{TodoItem, TodoStatus};
pub use trace::{TraceContext, TraceError};
pub use turn::{AnsweredCall, TurnDecoding, TurnRequest, TURN_KIND};
pub use wait::ModelWaitPhase;

use provenance::FactSource;

/// A single tool invocation requested by the model.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    /// Opaque identifier returned by the model (forwarded verbatim)
    pub id: String,
    pub name: String,
    /// Parsed JSON arguments
    pub args: Value,
}

/// A single content item in a rich tool output.
///
/// Most tools produce only `Text`.  Multimodal tools (e.g. `read_file` on an image,
/// `attach_file`) may produce a mix of `Text`, `Image`, and `Audio` items.
#[derive(Debug, Clone)]
pub enum ToolOutputPart {
    /// Plain UTF-8 text.
    Text(String),
    /// Base64 data URL: `data:<mime>;base64,<b64>`.
    Image(String),
    /// Base64 audio data URL: `data:audio/wav;base64,<b64>`.
    Audio(String),
}

/// The text a tool result takes in the conversation the model reads: a
/// failure carries the `error: ` prefix that the model and every renderer
/// key on, a success is `text` as it is.
pub fn tool_result_history_text(text: String, is_error: bool) -> String {
    if is_error {
        format!("error: {text}")
    } else {
        text
    }
}

/// The result of executing a tool.
///
/// ## Backward compatibility
/// `content` is always the plain-text representation of the output (the
/// concatenation of all `Text` parts).  Existing tools and tests that only
/// access `content` continue to work unchanged.
///
/// ## Image support
/// Tools that return images populate `parts` with a mix of [`ToolOutputPart::Text`]
/// and [`ToolOutputPart::Image`] items.  The agent maps these into the
/// appropriate `sven_model::ToolResultContent` variant when building the
/// conversation history.
#[derive(Debug, Clone)]
pub struct ToolOutput {
    pub call_id: String,
    /// Plain-text content - concatenation of all Text parts.
    /// Always set; always readable.  Backward-compatible field.
    pub content: String,
    /// Structured parts (text and/or images).  For tools that only return
    /// text this contains exactly one `Text` part mirroring `content`.
    pub parts: Vec<ToolOutputPart>,
    /// If true, the tool execution failed non-fatally (returned error message).
    pub is_error: bool,
    /// Where this result came from, when the tool itself resolved information
    /// rather than just acting on model-supplied arguments.
    ///
    /// Set only by resolving tools (`web_fetch`, `web_search`,
    /// `ask_question`, or an embedding application's own) - never by the
    /// model. The tool that resolved the information is the only party that
    /// knows where it came from, so this is where that knowledge travels with
    /// the result, for whoever consumes it.
    ///
    /// Boxed: `FactSource` carries several `String`s and a `Range`, and every
    /// `ToolOutput` (most of which never attach provenance at all) would
    /// otherwise pay for the largest variant's size.
    pub provenance: Option<Box<FactSource>>,
    /// Set instead of a real result when the tool cannot produce one without
    /// asking a human, and the answer may not arrive soon - see
    /// [`Self::parked`]. `content`/`is_error` carry no meaning on a parked
    /// output; a caller must check this field first.
    ///
    /// Boxed for the same reason as `provenance`: most `ToolOutput`s are
    /// never parked, so they shouldn't pay for `ParkedAnswer`'s size (it
    /// pushed the unboxed struct over clippy's `result_large_err` threshold).
    pub parked: Option<Box<ParkedAnswer>>,
    /// The artifacts the tool made or names, by handle. A client shows them;
    /// their bytes are never in the output. When a result carries artifacts
    /// its inline images are for the model only (see
    /// `SessionEvent::ToolCallFinished`).
    ///
    /// A boxed slice, not a `Vec`, for the reason `provenance` is boxed: it
    /// keeps the struct under clippy's `result_large_err` threshold.
    pub artifacts: Box<[ArtifactRef]>,
    /// What a record of the result keeps beside its text: whether the tool
    /// cut its output, and which version of a file it read. Boxed: most
    /// results carry neither.
    pub record: Option<Box<ResultRecord>>,
}

/// The answer a question gets when no person can answer it: a session with
/// no interactive terminal (headless, CI, a pipe, `acp serve`, a team member)
/// or an embedding host that installed no question handler.
///
/// It says so plainly rather than inventing a reply on the user's behalf:
/// the model reads it as the result of its question and carries on, naming
/// the assumption it made instead.
pub const NO_USER_ANSWER: &str = "No user is available to answer this question. \
Proceed on your best judgement and state the assumption you made.";

/// How the result of a `document_convert` call that the host's document
/// processing budget refused begins (`sven_tool_api::document_budget`). The
/// tool writes it before it reads anything, so a host's activity reports the
/// refusal by its stable reason (`document_budget`), never by its wording.
pub const DOCUMENT_BUDGET_REFUSED: &str = "Refused by the document processing budget: ";

/// Whether a tool call waits for a person's approval before it runs.
///
/// The mode's capability ceiling (what a mode allows at all) is not affected:
/// approval only ever decides whether an allowed call is put to a person
/// first.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalMode {
    /// Every call the mode allows runs without asking. The default.
    #[default]
    Auto,
    /// Every call that is not read-only is put to the user, with the tool
    /// and its command, path or arguments, and runs only once approved.
    /// Needs a person at an interactive terminal (or an embedding host's
    /// approval handler).
    Manual,
}

impl std::fmt::Display for ApprovalMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        })
    }
}

/// A question a tool could not answer itself, parked for a human.
///
/// Distinct from returning an error: an error says the call failed, while a
/// parked output says the call has not concluded *yet* and must not be
/// scored, retried, or treated as a completed turn.
#[derive(Debug, Clone, PartialEq)]
pub struct ParkedAnswer {
    /// The question text shown to the human.
    pub prompt: String,
    /// Offered choices, if any (empty for a free-form question).
    pub options: Vec<String>,
}

impl ToolOutput {
    /// Successful plain-text result.
    pub fn ok(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        let text = content.into();
        let call_id = call_id.into();
        Self {
            call_id,
            content: text.clone(),
            parts: vec![ToolOutputPart::Text(text)],
            is_error: false,
            provenance: None,
            parked: None,
            artifacts: Box::default(),
            record: None,
        }
    }

    /// Error result containing a plain-text error message.
    pub fn err(call_id: impl Into<String>, msg: impl Into<String>) -> Self {
        let text = msg.into();
        let call_id = call_id.into();
        Self {
            call_id,
            content: text.clone(),
            parts: vec![ToolOutputPart::Text(text)],
            is_error: true,
            provenance: None,
            parked: None,
            artifacts: Box::default(),
            record: None,
        }
    }

    /// The call cannot be answered without a human, and the answer may not
    /// arrive soon. `content`/`parts`/`is_error` are set to an explanatory
    /// placeholder for any caller that has not been updated to check
    /// [`Self::parked`] first (never read on the parking path itself).
    pub fn parked(
        call_id: impl Into<String>,
        prompt: impl Into<String>,
        options: Vec<String>,
    ) -> Self {
        let prompt = prompt.into();
        let placeholder = format!("(parked pending a human answer: {prompt})");
        Self {
            call_id: call_id.into(),
            content: placeholder.clone(),
            parts: vec![ToolOutputPart::Text(placeholder)],
            is_error: false,
            provenance: None,
            parked: Some(Box::new(ParkedAnswer { prompt, options })),
            artifacts: Box::default(),
            record: None,
        }
    }

    /// Attaches this result's provenance. Only a resolving tool's own
    /// construction site should call this - see [`Self::provenance`].
    #[must_use]
    pub fn with_provenance(mut self, source: FactSource) -> Self {
        self.provenance = Some(Box::new(source));
        self
    }

    /// Names the artifacts this result made or refers to, by handle.
    #[must_use]
    pub fn with_artifacts(mut self, artifacts: Vec<ArtifactRef>) -> Self {
        self.artifacts = artifacts.into_boxed_slice();
        self
    }

    /// Says the tool cut its output before returning it, and where the rest
    /// was ([`OutputCut`]), so a record of the result says it is partial.
    #[must_use]
    pub fn with_cut(mut self, cut: OutputCut) -> Self {
        self.record.get_or_insert_with(Box::default).cut = Some(cut);
        self
    }

    /// Says the failure is not the task's own but comes from `origin`
    /// ([`FailureOrigin`]), so a record of the result marks it for diagnosis.
    #[must_use]
    pub fn with_failure(mut self, origin: FailureOrigin) -> Self {
        self.record.get_or_insert_with(Box::default).failure = Some(origin);
        self
    }

    /// Names the version of the file the output was read from.
    #[must_use]
    pub fn with_file_version(mut self, file: FileVersion) -> Self {
        self.record.get_or_insert_with(Box::default).file = Some(file);
        self
    }

    /// Result with arbitrary parts (text and/or images).
    ///
    /// `content` is set to the concatenation of all Text parts.
    pub fn with_parts(call_id: impl Into<String>, parts: Vec<ToolOutputPart>) -> Self {
        let text = parts
            .iter()
            .filter_map(|p| match p {
                ToolOutputPart::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            call_id: call_id.into(),
            content: text,
            parts,
            is_error: false,
            provenance: None,
            parked: None,
            artifacts: Box::default(),
            record: None,
        }
    }

    /// Return `true` if this output contains at least one image part.
    pub fn has_images(&self) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(p, ToolOutputPart::Image(_)))
    }

    /// Return `true` if this output contains at least one audio part.
    pub fn has_audio(&self) -> bool {
        self.parts
            .iter()
            .any(|p| matches!(p, ToolOutputPart::Audio(_)))
    }
}

#[cfg(test)]
mod tool_output_tests {
    use super::*;

    #[test]
    fn ok_err_and_with_parts_carry_no_provenance_by_default() {
        assert!(ToolOutput::ok("c1", "hi").provenance.is_none());
        assert!(ToolOutput::err("c1", "boom").provenance.is_none());
        assert!(
            ToolOutput::with_parts("c1", vec![ToolOutputPart::Text("hi".into())])
                .provenance
                .is_none()
        );
    }

    #[test]
    fn with_provenance_attaches_the_given_fact_source() {
        let out = ToolOutput::ok("c1", "hi").with_provenance(FactSource::UserStated);
        assert_eq!(out.provenance, Some(Box::new(FactSource::UserStated)));
    }

    #[test]
    fn parked_carries_the_question_and_is_not_an_error() {
        let out = ToolOutput::parked(
            "c1",
            "Which framework?",
            vec!["Axum".into(), "Actix".into()],
        );
        assert!(
            !out.is_error,
            "a parked call has not failed - it has not concluded"
        );
        assert_eq!(
            out.parked,
            Some(Box::new(ParkedAnswer {
                prompt: "Which framework?".into(),
                options: vec!["Axum".into(), "Actix".into()],
            }))
        );
    }

    #[test]
    fn ok_err_and_with_parts_are_never_parked() {
        assert!(ToolOutput::ok("c1", "hi").parked.is_none());
        assert!(ToolOutput::err("c1", "boom").parked.is_none());
        assert!(
            ToolOutput::with_parts("c1", vec![ToolOutputPart::Text("hi".into())])
                .parked
                .is_none()
        );
    }
}

/// Describes the shape of a tool's text output for context-aware truncation.
///
/// When a tool result exceeds the configured token cap, the tool executor
/// (`sven-executors`) uses this category to pick the right extraction
/// strategy.  Each tool declares its own category; the executor never
/// hard-codes tool names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputCategory {
    /// Terminal / process output: keep the first 60 + last 40 lines so both
    /// the command preamble and the final result are visible.
    /// Suitable for: shell, run_terminal_command, gdb commands.
    HeadTail,
    /// Ordered match list: keep the leading matches so the model sees the
    /// highest-relevance results first.
    /// Suitable for: grep, search_codebase, read_lints.
    MatchList,
    /// File content: keep a head and tail window with a separator so the
    /// model sees both the top of the file (imports, declarations) and the
    /// end (recent changes).
    /// Suitable for: read_file, fs read operations.
    FileContent,
    /// Output the tool already bounded itself and ended with a footer that
    /// the model needs (a handle to the full output, an exit code). The
    /// footer is the final block, after the last blank line; global
    /// truncation, when it still applies, cuts the body and keeps the footer.
    /// Suitable for: shell.
    Bounded,
    /// Generic text: hard-truncate at the character boundary.
    /// Used for all tools that do not fit the categories above.
    #[default]
    Generic,
}

/// A tool schema - mirrors `sven_model::ToolSchema` but keeps this crate
/// independent from the model-provider crate.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
    /// Whether this tool comes from an external MCP server.
    ///
    /// MCP tools are placed after core tools in the prompt and get their own
    /// Anthropic cache breakpoint (BP2) so that toggling servers only
    /// invalidates the MCP section, not the stable core tools section (BP1).
    pub is_mcp: bool,
}

// ─── Session/event vocabulary ──────────────────────────────────────────────
//
// Pure data types named by the agent/UI event stream. They live here, below
// `sven-config`/`sven-machines`/`sven-tool-api`, so `SessionEvent` in this
// same crate can name them without pulling in config schema parsing, the
// machine implementations, or tool execution.

/// Which compaction strategy was executed when context compaction fired.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompactionStrategyUsed {
    /// The model wrote notes on a fork of the conversation (the real
    /// messages, then one instruction), and the notes replaced the history.
    Fork,
    /// Structured Markdown checkpoint with typed sections. Recorded by older
    /// versions; sessions that hold it still load.
    Structured,
    /// Legacy free-form narrative summary. Recorded by older versions.
    Narrative,
    /// Emergency fallback: history was dropped without a model summary call
    /// because the session was too large to fit even a compaction prompt.
    Emergency,
}

impl std::fmt::Display for CompactionStrategyUsed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompactionStrategyUsed::Fork => write!(f, "fork"),
            CompactionStrategyUsed::Structured => write!(f, "structured"),
            CompactionStrategyUsed::Narrative => write!(f, "narrative"),
            CompactionStrategyUsed::Emergency => write!(f, "emergency"),
        }
    }
}

/// One context compaction, as the conversation store remembers it.
///
/// The same facts as [`SessionEvent::ContextCompacted`], kept where a lagging
/// or dropped event stream cannot lose them.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CompactionRecord {
    /// The conversation thread that was compacted.
    pub thread: String,
    pub tokens_before: usize,
    pub tokens_after: usize,
    pub strategy: CompactionStrategyUsed,
    /// Agentic loop round in which compaction fired (0 = pre-submit).
    pub turn: u32,
}

/// A request that did not extend what its thread sent before, kept where a
/// lagging or dropped event stream cannot lose it: the same facts as
/// [`SessionEvent::ContextRewritten`], with the thread they belong to.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RewriteRecord {
    /// The conversation thread whose request rewrote.
    pub thread: String,
    /// The segment the request opened.
    pub segment: u32,
    /// What was rewritten.
    pub cause: ContextRewrite,
    /// What the history kept and what replaced the rest, when the history is
    /// what did not extend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<served_prompt::ReplacedSpan>,
}

/// Information about a connected peer (node proxy / list_peers).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PeerInfo {
    pub name: String,
    pub peer_id: String,
    pub connected: bool,
    pub can_delegate: bool,
}

/// A structured event streamed from a subagent over ACP.
///
/// This is a sven-native mirror of ACP `SessionUpdate` variants, kept
/// dependency-free so callers do not need to depend on the ACP crate.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SubagentUpdate {
    /// A chunk of assistant text (streamed).
    TextDelta(String),
    /// A chunk of thinking/reasoning text (streamed).
    ThinkingDelta(String),
    /// The subagent started a tool call.
    ToolCallStarted {
        id: String,
        name: String,
        args: Value,
    },
    /// A subagent tool call completed.
    ToolCallFinished {
        id: String,
        name: String,
        output: String,
        is_error: bool,
    },
    /// What the subagent's model was shown of a tool result, sent just before
    /// the call's `ToolCallFinished` (which carries the tool's own output):
    /// the counterpart of [`SessionEvent::ResultShown`] for a sub-agent.
    ResultShown {
        id: String,
        is_error: bool,
        shown: String,
        /// The tool's own output, where it differs from `shown`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<String>,
    },
    /// The subagent's turn is complete; `final_text` is the accumulated
    /// assistant response that the parent agent should use as the task result.
    Finished { final_text: String },
    /// The subagent timed out or terminated with an error.
    Failed { reason: String },
    /// Token usage / cost from the subagent (when API reports it, e.g. OpenRouter).
    TokenUsage { cost_usd: f64 },
    /// Where one of the subagent's model requests spent its input tokens
    /// (the token ledger; see [`ledger`]). Sent after the request's content,
    /// like the parent's closing `TokenUsage`.
    RequestLedger(Box<RequestBreakdown>),
    /// The tokens the subagent's turn used, reported once it finishes, so
    /// whoever pays for the parent pays for the subagent too.
    TokensUsed {
        /// Input tokens across the subagent's turn.
        input_tokens: u64,
        /// Output tokens across the subagent's turn.
        output_tokens: u64,
    },
}

/// The single, unified session event stream.
///
/// One enum serves both the kernel's outward observation plane and every
/// frontend, so there is no translator to keep in sync: it carries typed
/// payloads (consumers pattern-match on real types, not `Value`) plus
/// [`Transition`](SessionEvent::Transition), the kernel's per-dispatch trace
/// event. `sven-machines` re-exports it as `AgentEvent` and `sven-hsm` as
/// `UiEvent`; both names refer to this type.
///
/// Non-exhaustive: a consumer outside this workspace matches with a wildcard
/// arm, so a variant added later is not a breaking change for it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[non_exhaustive]
pub enum SessionEvent {
    /// A message the person sent to this session from another client (a
    /// browser, another terminal), to be shown as theirs. A message sent from
    /// the surface showing it is never echoed back as one.
    UserMessage(String),
    /// A text chunk streamed from the model.
    TextDelta(String),
    /// A complete text response from the model (after streaming finishes).
    TextComplete(String),
    /// A thinking/reasoning chunk from the model (extended thinking API).
    /// Consumers should accumulate deltas and finalise them into a Thinking
    /// segment when the model signals the end of the reasoning block.
    ThinkingDelta(String),
    /// A complete thinking/reasoning block (accumulated from `ThinkingDelta`).
    ThinkingComplete(String),
    /// The model has requested a tool call.
    ToolCallStarted(ToolCall),
    /// The model's reply as it was filed in the conversation, exactly as it
    /// arrived; the history every later request sends holds it unchanged.
    ReplyFiled(SampledReply),
    /// A note of the runtime filed in the conversation as a user-role message
    /// (a reply stopped before it ended, a retry after a loop).
    NoteFiled(String),
    /// A request that does not extend the thread's previous one: its system
    /// prompt, its tools or its history were rewritten. It opens `segment`;
    /// within a segment every request extends the one before.
    ContextRewritten {
        segment: u32,
        cause: ContextRewrite,
        /// What the request kept of the previous request's history and what
        /// stands in for the rest, when its history does not extend it. For
        /// the recorders in the process that ran the request (a trajectory
        /// holds it); never on the wire, so a remote client is not sent the
        /// conversation twice.
        #[serde(skip)]
        replaced: Option<Box<served_prompt::ReplacedSpan>>,
    },
    /// What the model is shown of a finished call, filed in the conversation
    /// just before the call's [`SessionEvent::ToolCallFinished`] (which
    /// carries the tool's own output, for people): the result truncated to
    /// the history's cap and a failure framed as `error: ...`. For whoever
    /// records the run; `raw` is the tool's own output where it differs.
    ResultShown {
        call_id: String,
        is_error: bool,
        shown: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<String>,
        /// What the tool said of its output beyond the text: a cut, the
        /// file version it read ([`ResultRecord`]).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record: Option<Box<ResultRecord>>,
    },
    /// A tool call finished.
    ToolCallFinished {
        call_id: String,
        tool_name: String,
        output: String,
        is_error: bool,
        /// Raster images the tool returned (bounded, see [`ShownImages`]),
        /// for a client that shows them. Omitted from the wire when empty, so
        /// an old client ignores it and an old host never sends it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<ToolImage>,
        /// The files the tool made or names, by handle (bounded, see
        /// [`ShownArtifacts`]); what a client shows. When a result carries
        /// artifacts, `images` is left empty: the tool's inline images are
        /// for the model only. Omitted from the wire when empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts: Vec<ArtifactRef>,
    },
    /// A long-running tool is reporting incremental progress. Consumers
    /// should update the spinner/status bar without adding a chat segment.
    ToolProgress { call_id: String, message: String },
    /// Context was compacted; statistics for the UI, and the summary the
    /// conversation now starts from.
    ContextCompacted {
        tokens_before: usize,
        tokens_after: usize,
        strategy: CompactionStrategyUsed,
        /// Agentic loop round in which compaction fired (0 = pre-submit).
        turn: u32,
        /// The notes that now stand in for the history they replaced: the
        /// message every later turn of the conversation stems from. `None`
        /// when nothing was summarised (an emergency trim drops history
        /// without notes). With several fork rounds, the notes that ended up
        /// in the thread.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// Current token usage update.
    ///
    /// Providers may emit this multiple times per turn with different fields
    /// populated (e.g. Anthropic sends input stats on `message_start` and
    /// output stats on `message_delta`). Fields not reported for this
    /// particular event are zero; consumers should only update their display
    /// when the relevant field is non-zero.
    TokenUsage {
        /// Input tokens processed this request (does NOT include cache hits).
        input: u32,
        /// Output tokens generated this request.
        output: u32,
        /// Tokens served from the provider's prompt cache this turn.
        cache_read: u32,
        /// Tokens written into the provider's prompt cache this turn.
        cache_write: u32,
        /// Running total of cache-read tokens across the whole session.
        cache_read_total: u32,
        /// Running total of cache-write tokens across the whole session.
        cache_write_total: u32,
        /// The model's maximum context window (tokens). Zero means unknown.
        max_tokens: usize,
        /// The model's maximum output tokens per completion. Zero means unknown.
        max_output_tokens: usize,
        /// Cost in USD when reported by the API (e.g. OpenRouter).
        cost_usd: Option<f64>,
        /// Where this request's input tokens went, reconciled with what the
        /// provider reported (see [`ledger`]). Sent once per request, as the
        /// last event of the response, on a `TokenUsage` whose counters are
        /// all zero; consumers that only track counters ignore it. `None`
        /// on every other `TokenUsage`, and on events recorded before the
        /// ledger existed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        breakdown: Option<Box<RequestBreakdown>>,
    },
    /// What served one model request and what it sampled, when the provider
    /// reported either; sent just before the request's closing `TokenUsage`.
    ResponseSampled(Box<Sampled>),
    /// The model has produced nothing real (no text, reasoning or tool-call
    /// chunk; keepalives do not count) for a while. Sent every few seconds
    /// until output arrives or the turn is aborted, so a surface can show
    /// "waiting for model" instead of looking hung. `elapsed_secs` counts
    /// from the request, or from the last real output once the model has
    /// started. Consumers update a status line; it is not conversation
    /// content.
    ModelWaiting {
        elapsed_secs: u64,
        phase: ModelWaitPhase,
    },
    /// The model server now serves a different adapter (or none) for the
    /// model this session is bound to, seen by a probe between turns.
    /// `context_window` is the window the server reports after the change.
    /// Consumers show it as a notice; it is not conversation content, and it
    /// is not [`SessionEvent::ModelChanged`], which means the session switched
    /// to another model.
    ServedModelChanged {
        model: String,
        from: Option<AdapterRef>,
        to: Option<AdapterRef>,
        context_window: Option<u32>,
    },
    /// Something the user should know that does not stop the run, such as a
    /// capability the served model lacks. Shown as a notice; never
    /// conversation content, and never a failure (that is `Error`).
    Warning(String),
    /// Where this session compacts and what room a response has: sent when a
    /// session starts and whenever the numbers change, so that no compaction
    /// or cut-off response comes as a surprise. Shown as a notice
    /// ([`context_budget_text`]); never conversation content.
    ContextBudget(ContextBudget),
    /// A stream of events could not deliver `count` of them: the consumer fell
    /// behind a bounded buffer and the oldest were discarded. Never emitted by
    /// the kernel; the stream that dropped the events inserts it at the gap,
    /// so a consumer that must see everything knows to resynchronise from the
    /// stored conversation instead.
    EventsDropped { count: u64 },
    /// The system hosting the session told the conversation something (see
    /// [`Notice`]). Shown as a notice, never as the person's message, and
    /// never a failure.
    Notice(Notice),
    /// What the person sent while the turn ran was given to it at a safe
    /// point (after the tool results in flight, before the model's next
    /// step): from here on the turn answers it too. `text` is what was
    /// delivered. A host that shows one answer per message ends the answer so
    /// far here and starts the steering message's.
    Steered { text: String },
    /// The agent has finished processing the current user turn.
    TurnComplete,
    /// The current run was aborted (via Ctrl+C or /abort). `partial_text`
    /// contains any assistant text that was streamed before the abort; it
    /// may be empty if the model had not yet produced any output.
    Aborted { partial_text: String },
    /// A recoverable error occurred.
    Error(String),
    /// The todo list was updated.
    TodoUpdate(Vec<TodoItem>),
    /// The session's standing goal changed (see [`goal`]): set, cleared,
    /// checked, a turn taken, or a new status. Carries the whole goal, so a
    /// surface shows what it last received.
    GoalUpdated(Box<goal::GoalUpdate>),
    /// The agent mode was changed.
    ModeChanged(AgentMode),
    /// The active model was changed by the agent tool. The string is a
    /// resolved `"provider/id"` identifier (e.g. `"anthropic/claude-opus-4-6"`).
    ModelChanged(String),
    /// The agent is asking the user a question (id links to `QuestionAnswer`).
    /// A `link` names a page the question asks the person to open; it is
    /// answered with [`LINK_ACCEPT`] or [`LINK_DECLINE`], and a surface that
    /// does not know the field still shows the question as text.
    Question {
        id: String,
        questions: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        link: Option<LinkToOpen>,
    },
    /// Answer to a previous `Question` event.
    QuestionAnswer { id: String, answer: String },
    /// Chat title generated from the first user message (LLM, low max_tokens).
    TitleGenerated(String),
    /// A completed delegate subtree - rendered as a collapsible summary segment.
    DelegateSummary {
        to_name: String,
        task_title: String,
        duration_ms: u64,
        status: String,
        result_preview: String,
    },
    /// A subagent was started via the task tool; the frontend creates a child
    /// session view.
    SubagentStarted {
        call_id: String,
        handle_id: String,
        description: String,
        /// Full prompt sent to the subagent; shown as the first user message.
        prompt: String,
        /// The directory the subagent works in, when it has one of its own
        /// (a recorded session names the revision it held). Omitted from the
        /// wire when unknown, so an older reader ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workdir: Option<std::path::PathBuf>,
    },
    /// A structured event streamed from a running subagent.
    SubagentEvent {
        /// Tool-call ID of the spawning `task` call (matches `ToolCallStarted`).
        call_id: String,
        /// Buffer handle identifying which subagent session this belongs to.
        handle_id: String,
        update: SubagentUpdate,
    },
    /// List of peers (from node proxy / list_peers).
    PeerList(Vec<PeerInfo>),
    /// The HSM kernel took a transition (full transition trace). Has no
    /// legacy `AgentEvent` equivalent; only the kernel's observation plane
    /// ever produced it.
    Transition {
        /// State label before the dispatch.
        from: String,
        /// State label after the dispatch.
        to: String,
        /// The kind of event dispatched.
        event: String,
    },
    /// A structured harness lifecycle event, streamed from a running
    /// harness. The run id links the run's events across a suspend and a
    /// resume - a resumed run keeps the id its checkpoint carried.
    Harness {
        /// The run the event belongs to.
        run_id: String,
        /// What happened.
        event: crate::harness::HarnessEvent,
    },
}
