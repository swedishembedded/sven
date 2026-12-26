// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! The turn assembler: folds a flat stream of user messages, assistant text,
//! tool calls and results, thinking and context-compaction events into
//! turn-shaped ATIF steps. Pure, so the same assembly runs in sven, in the
//! WebAssembly package and wherever a journal is turned into ATIF.

use atif::{
    CallResult, CallTiming, ContextManagement, GateDecision, MemoryRetrieval, MessageBody,
    ObservationEntry, SkillLoad, StepMetrics, StepObservation, StepOrigin, SubagentRef,
    ToolInvocation, TraceStep,
};
use serde_json::{Map, Value};
use sven_model::{ContentPart, Message, MessageContent, Role, ToolResultContent};
use sven_vocab::notice::ORIGIN as NOTICE_ORIGIN;
use sven_vocab::{Notice, RequestBreakdown, RequestRecord};

use crate::call_records::{makes_call, CallRecords};
use crate::compaction_details::ContextCompactionDetails;
use crate::trace_images::{ImageSink, TrajectoryImage};

// ── Turn assembly: streaming builder ────────────────────────────────────────

/// Buffered state for the [`TraceStep`] currently being assembled from a
/// run of non-turn-boundary events (assistant text / tool calls / tool
/// results folding into one agent turn).
#[derive(Debug, Default)]
struct PendingAgentStep {
    reasoning_content: Option<String>,
    /// The server's record of what it sampled for the reply, as it sent it.
    sampled: Option<String>,
    message_text: Option<String>,
    tool_calls: Vec<ToolInvocation>,
    observation_results: Vec<ObservationEntry>,
    metrics: Option<StepMetrics>,
    model_name: Option<String>,
}

impl PendingAgentStep {
    /// The reasoning and the server's record a reply's first message carries.
    /// Reasoning already filed for the step (a thinking block) stays.
    fn take_reply_parts(&mut self, msg: &Message) {
        if self.reasoning_content.is_none() {
            self.reasoning_content.clone_from(&msg.reasoning);
        }
        if let Some(raw) = &msg.sampled {
            self.sampled = Some(raw.get().to_string());
        }
    }
}

/// Streaming assembler that folds a flat stream of conversation events
/// (user messages, assistant text, tool calls, tool results, thinking
/// blocks, context-compaction markers) into turn-shaped [`TraceStep`]s.
///
/// ATIF's `StepObject` is turn-shaped, not event-shaped: one agent step
/// carries `reasoning_content` + `message` + `tool_calls` + `observation`
/// (the paired tool results) all together. This assembler implements the
/// merge rule sven's flat event stream needs:
///
/// - A user message always closes whatever agent step was pending and
///   starts a fresh `User` step (pushed immediately, never buffered).
/// - A `Thinking` event always closes whatever agent step was pending and
///   opens a *new* agent step, seeding its `reasoning_content` - a fresh
///   reasoning block signals a new LLM turn.
/// - Assistant text and tool calls fold into the agent step that is
///   currently open (creating one with no `reasoning_content` if none was
///   open yet), unless that step already holds a tool result: then the
///   model is answering again and the message opens a new step. One step is
///   therefore one model response with its calls and their results:
///   `call A → result A → call B, C → result B, C → text` is three agent
///   steps. Tool results fold into the open step.
/// - `ContextCompacted` always closes whatever agent step was pending and
///   is pushed immediately as its own `System` step.
/// - [`Self::finish`] flushes any still-open agent step and returns the
///   complete step list.
///
/// `step_id`s are assigned sequentially starting at 1 as steps are closed.
/// What a step without an image sink says in place of an image it was given.
const IMAGE_NOT_KEPT: &str = "[image not recorded: this record keeps no image files]";
/// The same for a sound.
const AUDIO_NOT_KEPT: &str = "[audio not recorded: this record keeps no audio files]";

#[derive(Debug, Default)]
pub struct StepAssembler {
    steps: Vec<TraceStep>,
    next_step_id: u64,
    pending: Option<PendingAgentStep>,
    records: CallRecords,
    /// Where the images of multimodal messages and tool results go; `None`
    /// leaves them out of the steps (a trajectory with no place for image
    /// files).
    images: Option<ImageSink>,
}

impl StepAssembler {
    /// Construct an empty assembler; the next step emitted will have
    /// `step_id == 1`.
    pub fn new() -> Self {
        Self {
            steps: Vec::new(),
            next_step_id: 1,
            pending: None,
            records: CallRecords::default(),
            images: None,
        }
    }

    /// Makes the steps carry the images of multimodal messages and tool
    /// results, as references to files [`Self::finish_with_images`] returns.
    #[must_use]
    pub fn recording_images(mut self) -> Self {
        self.images = Some(ImageSink::default());
        self
    }

    /// Construct an empty assembler continuing an existing trajectory: the
    /// next step emitted will have `step_id == next_step_id`.
    ///
    /// Used when appending new turns to a trajectory that already has
    /// `steps` on disk (e.g. `--trace`/`--load-trace` continuing a prior
    /// run) - pass `existing_step_count + 1` so the combined step sequence
    /// stays contiguous starting at 1, as
    /// `validate_trajectory` (`sven-atif`) requires.
    pub fn resuming(next_step_id: u64) -> Self {
        Self {
            steps: Vec::new(),
            next_step_id,
            pending: None,
            records: CallRecords::default(),
            images: None,
        }
    }

    /// Steps closed (pushed) so far, in order. Does **not** include any
    /// still-open pending agent step - call [`Self::finish`] to flush that.
    ///
    /// Useful for a real-time streaming consumer that wants to emit each step
    /// as soon as it is known complete, without waiting for the whole
    /// conversation to end: compare `closed_steps().len()` against a
    /// previously observed length to find newly-closed steps.
    pub fn closed_steps(&self) -> &[TraceStep] {
        &self.steps
    }

    /// Feed one [`Message`] into the assembler.
    ///
    /// `Role::System` messages are skipped (matching
    /// `chat_document::message_to_turn`'s existing convention: the agent
    /// regenerates its system prompt at runtime). Multimodal
    /// `MessageContent::ContentParts` messages are dropped unless the
    /// assembler [records images](Self::recording_images), as are the images
    /// of a tool result (its text stays).
    /// Records on the step just filed where its turn came from, under
    /// `extra.sven.origin`.
    pub fn label_last_step(&mut self, origin: &str) {
        self.annotate_last_step("origin", serde_json::json!(origin));
    }

    /// Records `value` on the step just filed, under `extra.sven.<key>`.
    pub fn annotate_last_step(&mut self, key: &str, value: serde_json::Value) {
        if let Some(step) = self.steps.last_mut() {
            let extra = step.extra.get_or_insert_with(|| serde_json::json!({}));
            if let Some(object) = extra.as_object_mut() {
                object
                    .entry("sven")
                    .or_insert_with(|| serde_json::json!({}))[key] = value;
            }
        }
    }

    /// Files a system message as a step of its own (source `system`), for a
    /// conversation whose system message is part of what it did.
    pub fn push_system(&mut self, text: &str) {
        self.flush_pending();
        self.push_immediate_step(StepOrigin::System, MessageBody::text(text.to_string()));
    }

    pub fn push_message(&mut self, msg: &Message) {
        match (&msg.role, &msg.content) {
            (Role::System, _) => {}
            // The host's word, not the person's: a step of source `system`
            // labelled `notice`, whose text is what the model was shown.
            (Role::User, MessageContent::Text(text)) if Notice::parse(text).is_some() => {
                self.push_system(text);
                self.label_last_step(NOTICE_ORIGIN);
            }
            (Role::User, MessageContent::Text(text)) => {
                self.flush_pending();
                self.push_immediate_step(StepOrigin::User, MessageBody::text(text.clone()));
            }
            (Role::User, MessageContent::ContentParts(parts)) if self.images.is_some() => {
                let segments = self.images.as_mut().map(|sink| sink.segments(parts));
                self.flush_pending();
                if let Some(segments) = segments {
                    self.push_immediate_step(StepOrigin::User, MessageBody::segments(segments));
                }
            }
            // No place for image files: the message's words are kept, and
            // each image or sound is said to be left out, never dropped
            // with the words around it.
            (Role::User, MessageContent::ContentParts(parts)) => {
                let text = parts
                    .iter()
                    .map(|part| match part {
                        ContentPart::Text { text } => text.clone(),
                        ContentPart::Image { .. } => IMAGE_NOT_KEPT.to_string(),
                        ContentPart::Audio { .. } => AUDIO_NOT_KEPT.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                self.flush_pending();
                self.push_immediate_step(StepOrigin::User, MessageBody::text(text));
            }
            (Role::Assistant, MessageContent::Text(text)) => {
                let pending = self.pending_for_response();
                pending.take_reply_parts(msg);
                pending.message_text = Some(match pending.message_text.take() {
                    Some(prev) => format!("{prev}\n{text}"),
                    None => text.clone(),
                });
            }
            (
                Role::Assistant,
                MessageContent::ToolCall {
                    tool_call_id,
                    function,
                },
            ) => {
                let invocation = crate::tool_invocation::tool_invocation(
                    tool_call_id,
                    &function.name,
                    &function.arguments,
                );
                let pending = self.pending_for_response();
                pending.take_reply_parts(msg);
                pending.tool_calls.push(invocation);
            }
            (
                Role::Tool,
                MessageContent::ToolResult {
                    tool_call_id,
                    content,
                },
            ) => {
                let body = match (content, self.images.as_mut()) {
                    (ToolResultContent::Parts(parts), Some(sink)) => {
                        MessageBody::segments(sink.tool_segments(parts))
                    }
                    _ => MessageBody::text(content.to_string()),
                };
                let entry = ObservationEntry::for_call(tool_call_id.clone(), body);
                self.pending_or_new().observation_results.push(entry);
            }
            _ => {}
        }
    }

    /// Feed a thinking/reasoning block into the assembler. Always closes any
    /// currently-open agent step and starts a new one seeded with this
    /// reasoning content.
    pub fn push_thinking(&mut self, content: &str) {
        self.flush_pending();
        self.pending_or_new().reasoning_content = Some(content.to_string());
    }

    /// Files the reasoning of a response whose request account may already be
    /// pending: it joins an open step that holds nothing but that account,
    /// and otherwise opens a step of its own like [`Self::push_thinking`].
    pub fn push_reasoning(&mut self, content: &str) {
        let only_metrics = self.pending.as_ref().is_some_and(|p| {
            p.reasoning_content.is_none()
                && p.message_text.is_none()
                && p.tool_calls.is_empty()
                && p.observation_results.is_empty()
        });
        if only_metrics {
            self.pending_or_new().reasoning_content = Some(content.to_string());
        } else {
            self.push_thinking(content);
        }
    }

    /// Marks where the conversation stopped extending what it sent before:
    /// the steps after this one belong to segment `segment`, opened because
    /// `cause` was rewritten (`system`, `tools`, `history`). When the history
    /// is what did not extend, `replaced` says how many leading messages of
    /// the previous request's history were kept (`kept`), the digest of the
    /// span after them (`replaced_sha256`) and what the next request carried
    /// instead (`replacement`), so its prompt rebuilds from the trajectory
    /// (the session store rebuilds it).
    pub fn push_context_rewritten(
        &mut self,
        segment: u32,
        cause: &str,
        replaced: Option<&sven_vocab::served_prompt::ReplacedSpan>,
    ) {
        self.flush_pending();
        let mut step = TraceStep::new(
            self.take_step_id(),
            StepOrigin::System,
            format!("context_rewritten: segment {segment} ({cause})"),
        );
        let mut sven = serde_json::json!({"segment": segment, "rewritten": cause});
        if let Some(replaced) = replaced {
            sven[crate::rewrite_keys::KEPT_KEY] = serde_json::json!(replaced.kept);
            sven[crate::rewrite_keys::REPLACED_SHA256_KEY] = serde_json::json!(replaced.sha256);
            sven[crate::rewrite_keys::REPLACEMENT_KEY] = serde_json::json!(replaced.replacement);
        }
        step.extra = Some(serde_json::json!({ "sven": sven }));
        self.steps.push(step);
    }

    /// Feed a context-compaction marker into the assembler. Always closes
    /// any currently-open agent step and is pushed immediately as its own
    /// `System` step, with the Section VII `context_management` convention
    /// object (`type: "compaction"`, `boundary: "replace"`) plus the full
    /// structured [`ContextCompactionDetails`] both nested under `extra`.
    pub fn push_context_compacted(
        &mut self,
        tokens_before: usize,
        tokens_after: usize,
        strategy: Option<&str>,
        turn: Option<u32>,
    ) {
        self.flush_pending();
        let details = ContextCompactionDetails {
            tokens_before,
            tokens_after,
            strategy: strategy.map(String::from),
            turn,
        };
        let mut step = TraceStep::new(
            self.take_step_id(),
            StepOrigin::System,
            format!("context_compaction: {tokens_before} -> {tokens_after} tokens"),
        );
        ContextManagement::new("compaction", "replace").insert_into_extra(&mut step.extra);
        let extra = step.extra.get_or_insert_with(|| Value::Object(Map::new()));
        extra.as_object_mut().expect("just ensured object").insert(
            "sven".to_string(),
            serde_json::to_value(&details).expect("always serializes"),
        );
        self.steps.push(step);
    }

    /// Attach a completed subagent's embedded-trajectory reference to the
    /// *currently pending* agent step (creating one if none is open yet) as
    /// an additional observation result, carrying a [`SubagentRef`]
    /// (embedded form, resolved via `trajectory_id`) pointing at
    /// `child_trajectory_id`.
    ///
    /// # Why attach instead of closing the step
    ///
    /// The obvious-looking alternative - flush whatever's pending and push a
    /// standalone `System` marker step instead - is wrong for a *streaming*
    /// caller: the `task` tool call that
    /// spawned the subagent is itself part of the currently-pending step
    /// (its `ToolCallStarted` always arrives before the subagent's own
    /// completion signal), and that tool call's own result observation
    /// hasn't necessarily arrived yet either. Flushing here would split the
    /// tool call from its eventual tool-result observation across two
    /// different steps - which `atif::validate::validate_trajectory`'s
    /// `DanglingSourceCallId` rule rejects, since a `source_call_id` must
    /// resolve against a `tool_calls` entry in the *same* step. Attaching to
    /// the still-open pending step instead keeps everything about this turn
    /// (the tool call, its result, and the subagent it delegated to)
    /// together in one step, the same way a plain tool call's result does.
    /// (This was found by testing against a real `task`-tool run, not
    /// designed up front - see the CI runner's `event::finalize_subagent_child`.)
    ///
    /// `source_call_id`, when given, is the spawning tool call's id (e.g.
    /// the `task` call's `tool_call_id`) - passing it correlates this
    /// observation with that `tool_calls` entry the same way the tool's own
    /// result observation will.
    ///
    /// The caller is responsible for appending the completed child
    /// `Trajectory` itself to the eventual `Trajectory.subagent_trajectories`
    /// once one is assembled (see `sven_ci::runner::event`'s `SubagentEvent`
    /// handling).
    pub fn push_subagent_embedded(
        &mut self,
        source_call_id: Option<&str>,
        child_trajectory_id: &str,
        child_session_id: Option<&str>,
    ) {
        let entry = ObservationEntry {
            source_call_id: source_call_id.map(str::to_string),
            content: None,
            subagent_trajectory_ref: Some(vec![SubagentRef {
                trajectory_id: Some(child_trajectory_id.to_string()),
                trajectory_path: None,
                session_id: child_session_id.map(str::to_string),
                extra: None,
            }]),
            extra: None,
        };
        self.pending_or_new().observation_results.push(entry);
    }

    /// Record one model request's token ledger on the agent step being
    /// assembled (see [`crate::step_ledger`]).
    pub fn push_request_ledger(&mut self, request: &RequestBreakdown) {
        crate::step_ledger::record_request(&mut self.pending_or_new().metrics, request);
    }

    /// Records one model request's account on the agent step being assembled
    /// (see [`crate::step_request`]).
    pub fn push_request(&mut self, request: &RequestRecord) {
        let pending = self.pending_or_new();
        crate::step_request::record_response(
            &mut pending.metrics,
            &mut pending.model_name,
            request,
        );
    }

    /// Records the gate's decision about a call, as `extra.sven.gate` of the
    /// step that made it. May come before the call, while its step is open, or
    /// after the step closed; the step is found either way.
    pub fn push_gate_decision(&mut self, decision: GateDecision) {
        let call_id = decision.call_id.clone();
        self.records.add_decision(decision);
        self.reannotate_closed_step_of(&call_id);
    }

    /// Records what a memory retrieval returned, as `extra.sven.memory` of the
    /// step that made the call. Timing is as for [`Self::push_gate_decision`].
    pub fn push_memory_retrieval(&mut self, retrieval: MemoryRetrieval) {
        let call_id = retrieval.call_id.clone();
        self.records.add_retrieval(retrieval);
        self.reannotate_closed_step_of(&call_id);
    }

    /// Records which skill a load put into the model's context, as
    /// `extra.sven.skill` of the step that made the call. Timing is as for
    /// [`Self::push_gate_decision`].
    pub fn push_skill_load(&mut self, load: SkillLoad) {
        let call_id = load.call_id.clone();
        self.records.add_skill_load(load);
        self.reannotate_closed_step_of(&call_id);
    }

    /// Records how long a tool call ran, as `extra.sven.timing` of the step
    /// that made the call. Timing is as for [`Self::push_gate_decision`].
    pub fn push_call_timing(&mut self, timing: CallTiming) {
        let call_id = timing.call_id.clone();
        self.records.add_timing(timing);
        self.reannotate_closed_step_of(&call_id);
    }

    /// Records what became of a call's result, on the call's observation
    /// result: its content becomes what the model was shown, a failure is
    /// marked and the tool's own output kept where it differs. Timing is as
    /// for [`Self::push_gate_decision`].
    pub fn push_call_result(&mut self, result: CallResult) {
        let call_id = result.call_id.clone();
        self.records.add_result(result);
        self.reannotate_closed_step_of(&call_id);
    }

    /// Flush any still-open agent step and return the complete, ordered
    /// list of assembled steps.
    pub fn finish(mut self) -> Vec<TraceStep> {
        self.flush_pending();
        self.steps
    }

    /// Like [`Self::finish`], with the image files the steps refer to.
    pub fn finish_with_images(mut self) -> (Vec<TraceStep>, Vec<TrajectoryImage>) {
        self.flush_pending();
        let images = self.images.take().map(ImageSink::into_images);
        (self.steps, images.unwrap_or_default())
    }

    /// The agent step an assistant message belongs to. A step that already
    /// holds a tool result is complete: its response's calls were answered, so
    /// what the model says next is a new response and opens a new step. The
    /// calls of one response (no result between them) stay in one step.
    fn pending_for_response(&mut self) -> &mut PendingAgentStep {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| !p.observation_results.is_empty())
        {
            self.flush_pending();
        }
        self.pending_or_new()
    }

    fn pending_or_new(&mut self) -> &mut PendingAgentStep {
        self.pending.get_or_insert_with(PendingAgentStep::default)
    }

    fn flush_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let step_id = self.take_step_id();
        self.steps
            .push(Self::pending_to_step(&pending, step_id, &self.records));
    }

    /// Rewrites the call records of a closed step that made `call_id`. A call
    /// of the open step, or one not yet made, is annotated when its step is
    /// built.
    fn reannotate_closed_step_of(&mut self, call_id: &str) {
        if let Some(step) = self.steps.iter_mut().rev().find(|s| makes_call(s, call_id)) {
            self.records.annotate(step);
        }
    }

    /// Build the `TraceStep` a [`PendingAgentStep`] would become if flushed,
    /// without consuming it - the shared core of [`Self::flush_pending`] and
    /// [`Self::snapshot_including_pending`].
    fn pending_to_step(
        pending: &PendingAgentStep,
        step_id: u64,
        records: &CallRecords,
    ) -> TraceStep {
        let mut step = TraceStep::new(
            step_id,
            StepOrigin::Agent,
            MessageBody::text(pending.message_text.clone().unwrap_or_default()),
        );
        step.reasoning_content = pending.reasoning_content.clone();
        step.metrics = pending.metrics.clone();
        step.model_name = pending.model_name.clone();
        step.tool_calls = if pending.tool_calls.is_empty() {
            None
        } else {
            Some(pending.tool_calls.clone())
        };
        step.observation = if pending.observation_results.is_empty() {
            None
        } else {
            Some(StepObservation {
                results: pending.observation_results.clone(),
            })
        };
        records.annotate(&mut step);
        if let Some(raw) = &pending.sampled {
            let extra = step.extra.get_or_insert_with(|| serde_json::json!({}));
            if !extra["sven"].is_object() {
                extra["sven"] = serde_json::json!({});
            }
            extra["sven"][crate::SAMPLED_KEY] = serde_json::json!(raw);
        }
        step
    }

    /// All closed steps plus a snapshot of any still-open pending agent step,
    /// without consuming the assembler or mutating its state (unlike
    /// [`Self::finish`]).
    ///
    /// Useful for an abrupt-exit flush (timeout, interrupt, fatal error) that
    /// wants to record interim progress - including a turn that was cut off
    /// mid-tool-call - before the process exits, mirroring the crash-
    /// survivability guarantee the old per-event JSONL flush provided.
    pub fn snapshot_including_pending(&self) -> Vec<TraceStep> {
        let mut steps = self.steps.clone();
        if let Some(pending) = &self.pending {
            steps.push(Self::pending_to_step(
                pending,
                self.next_step_id,
                &self.records,
            ));
        }
        steps
    }

    fn push_immediate_step(&mut self, source: StepOrigin, message: MessageBody) {
        let step = TraceStep::new(self.take_step_id(), source, message);
        self.steps.push(step);
    }

    /// The id of the step the last message went to: the open agent step's, or
    /// the last closed one's.
    #[must_use]
    pub fn last_step_id(&self) -> u64 {
        self.next_step_id - u64::from(self.pending.is_none())
    }

    fn take_step_id(&mut self) -> u64 {
        let id = self.next_step_id;
        self.next_step_id += 1;
        id
    }
}

/// Batch convenience: assemble a `Vec<Message>` history into `Vec<TraceStep>`
/// in one call. Built directly on [`StepAssembler`]; since `Message` alone
/// carries no thinking/context-compaction events, this is equivalent to
/// feeding each message through [`StepAssembler::push_message`] in order.
pub fn messages_to_steps(messages: &[Message]) -> Vec<TraceStep> {
    let mut assembler = StepAssembler::new();
    for msg in messages {
        assembler.push_message(msg);
    }
    assembler.finish()
}
