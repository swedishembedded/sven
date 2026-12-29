// Copyright (c) 2024-2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Single-turn effect executor - the kernel-native turn engine.
//!
//! Handles `Effect::CallLlm { request: {"kind": "turn", ...} }` emitted by
//! any machine that uses `loop_core` (`sven-machines`).  For each turn:
//!
//! 1. Deserialises the [`TurnRequest`] from the effect payload.
//! 2. Loads a snapshot of the named thread from the shared [`ThreadStore`].
//! 3. Resolves the model provider (per-state override or default).
//! 4. Resolves tool schemas from the registry for the requested tool names.
//! 5. Calls [`sven_turn::stream_turn()`] which streams a single model response,
//!    collecting proposed tool calls (accumulation-only, no dispatch).
//! 6. Appends the assistant turn (text + tool-call messages) to the thread
//!    **append-only** (cache-safety invariant).
//! 7. Annotates each proposed tool call with its [`sven_hsm::ToolCapability`] via
//!    `registry.capability_of`.
//! 8. Registers `call_id → thread` in the shared registry so
//!    [`crate::ToolExecutor`] can append results to the right thread.
//! 9. Posts `Event::LlmTurnComplete { thread, text, tool_calls }` inward
//!    (or `Event::LlmFailed` on error), followed by `UiEvent::TurnComplete`
//!    on the outward plane.
//!
//! # TurnComplete ordering guarantee
//!
//! `UiEvent::TurnComplete` is emitted **after** the inward completion event
//! is already in the kernel queue, preventing the TUI from marking the turn
//! complete before the machine has transitioned. A request that carries
//! `machine_ends_turn` gets no `TurnComplete` from here at all: its machine
//! announces the end of the turn itself once it is at rest, because a reply
//! without tool calls can still be followed by a question, a retry or the
//! next step of a goal (see `TurnExecutor::end_turn`).
//!
//! # Cancellation
//!
//! A shared cancel slot allows a frontend (Esc/Ctrl+C/`/abort` in the TUI, the
//! thinking-token/time watchdog, ACP's `cancel()`, ...) to abort an in-flight
//! turn. Cancellation is deliberately **not** reported as a failure: the text
//! streamed so far is teed into a local accumulator as it arrives (so it
//! survives the dropped `stream_turn` future), persisted to the thread as an
//! assistant message tagged `[aborted]` so the next turn knows it was cut
//! off, and surfaced as `Event::UserCancelled` + `UiEvent::Aborted
//! { partial_text }` rather than `Event::LlmFailed` + `UiEvent::Error`. This
//! matters because `LlmFailed` is handled as a *real* failure, the wrong
//! response to a turn the user deliberately cut short. `UiEvent::Aborted` is terminal on its own
//! (see every consumer: `RuntimeRunner`, `KernelAgent`, ACP's prompt loop),
//! so unlike the error path it is not followed by a separate `TurnComplete`.
//! A request that carries `machine_ends_turn` gets no `Aborted` from here
//! either: its machine ends the stopped turn itself, once, and a cut-off
//! reply's text is reported as `TextComplete`.
//!
//! A cut-off nobody asked for (the thinking-token or thinking-time watchdog)
//! still ends the turn this way, but is preceded by a `UiEvent::Error` naming
//! the limit and the setting that raises it, so a headless run ends as a
//! failure with its reason (exit 1, outcome `agent_error`) and an embedding
//! application sees an error instead of a reply. A person's cancel emits none.
//!
//! # Empty turns
//!
//! A turn with no text and no tool calls is tolerated once per thread -
//! `GeneratingAction::EmptyTurn` nudges the model to try again - but a
//! streak of `EMPTY_TURN_FAILURE_THRESHOLD` consecutive empty turns on the
//! same thread fails the turn instead of letting the run silently "succeed"
//! with no output. This guards against providers that admit a streaming
//! request (`HTTP 200` + SSE) and only discover mid-stream that it can't be
//! served, since headless mode otherwise treats `UiEvent::TurnComplete` as
//! "the run finished successfully" regardless of what it actually produced.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sven_decision::telemetry::DecisionTelemetry;
use sven_hsm::{Effect, Event, ObservationSink, ToolCallId, UiEvent};
use sven_kernel::{EffectExecutor, EventSink};
use sven_model::{Message, ResponseFormat, Role};
use sven_tool_registry::ToolRegistry;
use sven_turn::trace::{Outcome, Stage};
use sven_turn::{to_model_schemas, AbortedError, ModelResolver};
use sven_vocab::{Notice, TurnRequest};
use tokio::sync::{mpsc, oneshot, Mutex as TokioMutex};
mod compaction;
mod conclude;
mod context_view;
mod conversation;
mod cost_gate;

pub use cost_gate::CostPolicy;
mod attach;
mod builder;
mod instructions;
mod interrupted;
mod limits;
mod models;
mod outcomes;
mod overflow;
mod replies;
mod segments;

pub use limits::CompactionConfig;

use conclude::ConcludedTurn;
use outcomes::{
    turn_deadline, EMPTY_TURN_FAILURE_THRESHOLD, LOOP_NOTE, TOOL_CALL_LOOP_NOTE,
    TRUNCATED_TURN_FAILURE_THRESHOLD,
};

use crate::chunks::ContextAssembler;
use crate::notices;
use crate::thread_store::{append_messages, machine_answers, snapshot_thread, ThreadStore};
use crate::usage_gate::UsageGate;

/// Executes single-turn `CallLlm { kind: "turn" }` effects.
///
/// Owns a reference to the shared [`ThreadStore`] and the
/// `call_id → thread` registry populated for [`crate::ToolExecutor`].
pub struct TurnExecutor {
    /// Default model used when the request does not name a per-state override.
    default_model: Arc<dyn sven_model::ModelProvider>,
    /// Optional resolver for per-state model overrides.
    model_resolver: Option<ModelResolver>,
    /// Shared tool registry; tool schemas and capabilities are resolved here.
    tools: Arc<ToolRegistry>,
    /// Append-only per-thread conversation history.
    store: Arc<Mutex<ThreadStore>>,
    /// Maps `call_id → (thread_id, original_call_id)`; fed to `ToolExecutor`
    /// so results land on the right thread using the exact id the LLM assigned.
    call_id_to_thread: Arc<Mutex<HashMap<ToolCallId, (String, String)>>>,
    /// Shared cancel slot; a sender stored here is dropped by the TUI abort
    /// handler to interrupt an in-flight stream.
    cancel_handle: Arc<TokioMutex<Option<oneshot::Sender<()>>>>,
    /// Consecutive-empty-turn counter per thread; see the module docs and
    /// `EMPTY_TURN_FAILURE_THRESHOLD`. Internal to this executor - not
    /// shared with `ToolExecutor` like `call_id_to_thread` is.
    empty_turns: Arc<Mutex<HashMap<String, u32>>>,
    /// When set (`--no-tools`), no tool schemas are ever sent to the model -
    /// the request carries only the conversation messages. Pairs with
    /// `ToolExecutor::with_no_tools` so a tool call is refused even if one
    /// somehow still arrives.
    no_tools: bool,
    /// Proactive-compaction configuration (`AgentConfig`'s `compaction_*`
    /// fields). See [`CompactionConfig`] and [`Self::with_compaction_config`].
    compaction: CompactionConfig,
    /// Running `(cache_read_total, cache_write_total)` per thread, across
    /// every turn in the session - what `UiEvent::TokenUsage.cache_read_total`/
    /// `cache_write_total` are documented to report but, before this field
    /// existed, always came back `0` (`stream_turn` only sees one turn at a
    /// time and has no memory of prior ones).
    cache_totals: Arc<Mutex<HashMap<String, (u64, u64)>>>,
    /// Limits forwarded to every `stream_turn` call (main turn and
    /// compaction turn alike). See [`Self::with_turn_limits`].
    limits: sven_turn::TurnLimits,
    /// The session's trace: each request this executor makes is a stage of
    /// the turn in flight, and carries its context to the model server.
    trace: sven_turn::trace::TurnTrace,
    /// What the session was already warned about, so each warning is said
    /// once however many turns it applies to.
    warned: notices::Warned,
    /// The request being answered leaves the end of the person's turn to its
    /// machine ([`TurnRequest::machine_ends_turn`]); see [`Self::end_turn`].
    machine_ends_turn: bool,
    /// Decision accounting charged to the next request's ledger record.
    decisions: Option<Arc<DecisionTelemetry>>,
    /// Builds the context view of each request when addressable context is on.
    context: Option<ContextAssembler>,
    /// How a demotion is weighed against the provider's prompt cache.
    cost: CostPolicy,
    /// What the previous requests left in that cache.
    cache_usage: Arc<Mutex<cost_gate::CacheUsage>>,
    /// What the server counted for each thread's last request: the base of
    /// the compaction trigger's estimate, which the chars/4 heuristic alone
    /// gets wrong by tens of percent on code.
    prompt_counts: Arc<limits::PromptCounts>,
    /// What compaction and the retries after it remember between requests.
    recovery: compaction::Recovery,
    /// The gate's view of the request being built.
    cache_ctx: Option<crate::CacheContext>,
    /// The rebuild decisions made for the request being built, for its record.
    rebuilds: Vec<sven_vocab::cost::RebuildRecord>,
    /// Activates and announces conditional instructions each turn.
    instructions: Option<Arc<sven_turn::instructions::Activator>>,
    /// The run's deadline, announced on the newest message of every request.
    time_budget: Option<sven_turn::TimeBudget>,
    /// The host's loop block for the conversation (SL-SPEC-014 AWR-2), put on
    /// the newest message of every request and never stored.
    loop_block: Option<sven_turn::SharedLoopBlock>,
    /// Per thread, the time notices its requests carried (kept append-only).
    time_notices: std::collections::HashMap<String, sven_turn::NoticeReplay>,
    /// The guidance of servers that answered after the prompt was built.
    late_guidance: Option<sven_turn::LateGuidance>,
    /// What a request's `attachments` are relative to: the project root.
    attachment_root: Option<std::path::PathBuf>,
    /// What each thread sent last, to tell where a segment ends.
    segments: segments::Segments,
    /// The tools the person named, held by the host until the next request
    /// loads them; see [`Self::with_mentions`].
    mentions: Option<sven_tool_registry::MentionedTools>,
    /// Told each request's usage before the request completes, and asked
    /// before the next is sent; see [`UsageGate`].
    usage_gate: Option<Arc<dyn UsageGate>>,
    /// Takes the turns a harness run's `conversation` steps ask for: the
    /// conversation the run was started in owns them.
    conversation_turns: Option<Arc<dyn crate::ConversationTurns>>,
}

impl TurnExecutor {
    /// Reports that the person's turn has ended - unless the request being
    /// answered leaves that to its machine, which announces it once it is at
    /// rest (a reply can be followed by a question, a retry or a goal's next
    /// step, none of which a turn executor can see).
    fn end_turn(&self, obs: &ObservationSink) {
        if !self.machine_ends_turn {
            obs.emit(UiEvent::TurnComplete);
        }
    }

    /// Files a host's notice in `thread` as the `User`-role message
    /// [`Notice::frame`] makes, and announces it. It is never a `System`
    /// message: a driver keeps only the last system message as the system
    /// prompt, so one added mid-conversation would replace the agent's
    /// instructions.
    fn record_notice(&self, thread: &str, notice: &Notice, obs: &ObservationSink) {
        if let Ok(mut store) = self.store.lock() {
            store.append(thread, Message::user(notice.frame()));
        }
        obs.emit(UiEvent::Notice(notice.clone()));
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl EffectExecutor for TurnExecutor {
    async fn execute(&mut self, effect: Effect, sink: &EventSink, obs: &ObservationSink) {
        let request = match effect {
            Effect::CallLlm { request } => request,
            Effect::CompactContext { thread, refusal } => {
                return self.answer_compaction(&thread, refusal, sink, obs).await;
            }
            Effect::RecordNotice { thread, notice } => {
                return self.record_notice(&thread, &notice, obs);
            }
            _ => return,
        };
        self.machine_ends_turn = TurnRequest::ends_turn_by_machine(&request);
        // A run out of budget asks no model again. Its stop is already
        // decided (the gate was told the last request's usage before that
        // request completed); the host delivers it, so nothing is posted.
        if self.usage_gate.as_ref().is_some_and(|gate| gate.closed()) {
            self.end_turn(obs);
            return;
        }

        if !TurnRequest::is_turn(&request) {
            tracing::warn!("TurnExecutor received a non-turn CallLlm; ignoring");
            let _ = sink
                .emit(Event::LlmFailed {
                    error: "turn executor received a non-turn request".into(),
                })
                .await;
            self.end_turn(obs);
            return;
        }

        let mut req = match TurnRequest::from_value(request) {
            Ok(r) => r,
            Err(e) => {
                let msg = format!("failed to deserialise TurnRequest: {e}");
                let _ = sink.emit(Event::LlmFailed { error: msg }).await;
                self.end_turn(obs);
                return;
            }
        };

        if req.thread == sven_vocab::loop_calls::CONVERSATION_THREAD {
            self.conversation_turn(&req, sink).await;
            self.end_turn(obs);
            return;
        }
        let building = self.trace.open(Stage::PromptBuild);
        let thread_id = req.thread.clone();
        // A turn a harness asked for is judged by the harness: an empty reply
        // is its to retry or to name, not the executor's to count as a streak
        // across the checks and repairs between turns.
        let judged_by_harness = req.origin.is_some();
        if let Some(ms) = req.delay_ms {
            sven_rt::sleep(std::time::Duration::from_millis(ms)).await;
        }
        let model = match self.resolve_role(&req) {
            Ok(model) => model,
            Err(error) => {
                obs.emit(UiEvent::Error(error.clone()));
                let _ = sink.emit(Event::LlmFailed { error }).await;
                self.end_turn(obs);
                return;
            }
        };

        // The instruction's attachments are loaded before anything is
        // appended, so a turn that cannot show its files leaves no trace.
        let instruction = if req.attachments.is_empty() || req.instruction.is_empty() {
            Message::user(&req.instruction)
        } else {
            let root = self.attachment_root.as_deref();
            match attach::instruction_parts(
                &req.instruction,
                &req.attachments,
                root,
                model.as_ref(),
            )
            .await
            {
                Ok(parts) => Message::user_with_parts(parts),
                Err(error) => {
                    obs.emit(UiEvent::Error(error.clone()));
                    let _ = sink.emit(Event::LlmFailed { error }).await;
                    self.end_turn(obs);
                    return;
                }
            }
        };
        // Answer the calls the machine answered itself, then the instruction: a valid history.
        let answers = machine_answers(&self.call_id_to_thread, &req.answered_calls);
        let answered = match self.store.lock() {
            Ok(mut s) => {
                let answered = s.answer_open_calls(&thread_id, &answers);
                s.open_thread(&thread_id, req.system.as_deref());
                if !req.instruction.is_empty() {
                    match &req.origin {
                        Some(origin) => s.append_labeled(&thread_id, instruction, origin),
                        None => s.append(&thread_id, instruction),
                    }
                }
                answered
            }
            Err(_) => Vec::new(),
        };
        // Every result in the thread is observed: an observer that folds the
        // conversation from observations (an embedded agent's record, a
        // frontend's transcript) would otherwise hold one message fewer than
        // the thread for every call the machine answered.
        for call in answered {
            obs.emit(UiEvent::ResultShown {
                call_id: call.call_id.clone(),
                is_error: true,
                shown: call.answer.clone(),
                raw: None,
                record: None,
            });
            obs.emit(UiEvent::ToolCallFinished {
                call_id: call.call_id,
                tool_name: self
                    .tools
                    .offered_name(&call.tool_name)
                    .unwrap_or(call.tool_name),
                output: call.answer,
                is_error: true,
                images: Vec::new(),
                artifacts: Vec::new(),
            });
        }
        // A steering message is in the thread now: said, before the model sees it.
        if req.origin.as_deref() == Some(sven_vocab::turn::STEER_ORIGIN) {
            obs.emit(UiEvent::Steered {
                text: req.instruction.clone(),
            });
        }

        // Snapshot the thread before any async I/O (guard is dropped immediately
        // by the helper so it is never held across an await boundary).
        let mut messages = snapshot_thread(&self.store, &thread_id);
        let system_sections = self
            .store
            .lock()
            .ok()
            .and_then(|s| s.system_sections(&thread_id));
        if let Some(note) =
            instructions::announce(self.instructions.as_deref(), &req, &messages, sink).await
        {
            messages.push(instructions::file_note(&self.store, &thread_id, note, obs));
        }

        // Resolve tool schemas: named list takes priority; fall back to all-mode.
        // `--no-tools` overrides whatever the requesting machine asked for -
        // the model never sees a single tool definition. The context view is
        // decided with them: a request that carries a reference offers the tool
        // that expands it (see `context_view`).
        self.cache_ctx = self.cache_context(model.as_ref());
        self.rebuilds.clear();
        let planned = self.plan_request(&req, &messages);
        let expandable = context_view::offers_expansion(&planned.offered);
        let mut view = planned.view;
        let withheld_tools = planned.offered.withheld;
        let mut tool_schemas = to_model_schemas(planned.offered.schemas);
        self.offer_fork_tools(model.as_ref(), &tool_schemas);
        self.record_offered_tools(&thread_id, &tool_schemas);
        if !planned.activate.is_empty() {
            let _ = sink
                .emit(Event::ToolsActivated {
                    names: planned.activate,
                })
                .await;
        }

        notices::report_served_model_change(model.as_ref(), obs);

        // Observable request shape (debug level → `-v` stderr in headless
        // mode). The e2e suite asserts on `tool_schemas=`/`system_messages=`
        // to pin the --no-tools/--no-system/--bare contract - keep the field
        // names stable.
        tracing::debug!(
            thread = %thread_id,
            messages = messages.len(),
            system_messages = messages
                .iter()
                .filter(|m| matches!(m.role, Role::System))
                .count(),
            tool_schemas = tool_schemas.len(),
            "TurnExecutor: sending completion request"
        );

        // Fail fast when the request is too large for the model's known
        // effective window (the live-probed, clamped one when a probe
        // succeeded), instead of letting the server reject it. No gate at all
        // when the window isn't known - see
        // `sven_model::budget::effective_input_budget`'s doc comment.
        let context_window = model.catalog_context_window();
        let limits = self.limits.clone().with_turn_decoding(&req.decoding);
        let offering_tools = !tool_schemas.is_empty();
        let warned = &mut self.warned;
        notices::warn_before_request(warned, model.as_ref(), offering_tools, &limits, obs);
        let configured_max_output =
            limits.cap_output(limits::response_cap(model.as_ref(), context_window));
        self.announce_budget(context_window, configured_max_output, obs);
        let mut estimate = sven_model::budget::estimate_request_tokens(
            view.as_ref().map_or(&messages, |v| &v.0),
            &tool_schemas,
        );

        // Proactive compaction, before the hard gate below and before every
        // request, so also between the rounds of a tool loop.
        let due = self.compaction_due(
            &thread_id,
            view.as_ref().map_or(&messages, |v| &v.0),
            estimate,
            context_window,
            configured_max_output,
        );
        let recoverable =
            due.or_else(|| self.compaction_fit(context_window, configured_max_output));
        if let Some(fit) = due {
            messages = self
                .compact_thread(&thread_id, messages, model.as_ref(), fit, obs)
                .await;
            view = self.reassemble_view(&messages, expandable);
            estimate = sven_model::budget::estimate_request_tokens(
                view.as_ref().map_or(&messages, |v| &v.0),
                &tool_schemas,
            );
        }
        // Judged as compaction judges it: by the server's count of what it was
        // sent, where there is one, since the plain estimate also counts the
        // reasoning kept with each reply and never sent back.
        let sent = view.as_ref().map_or(&messages, |v| &v.0);
        let (estimate, _) = self.prompt_counts.estimate(&thread_id, sent, estimate);
        let (mut messages, context_view) = match view {
            Some((assembled, record)) => {
                self.mark_view_sent(&record);
                (assembled, Some(record))
            }
            None => (messages, None),
        };
        // Last, on the copy that goes out: the stored thread never holds the
        // notice; the requests carry every notice they ever sent, so each
        // begins with the whole previous one.
        if let Some(block) = &self.loop_block {
            block.apply(&mut messages);
        }
        if let Some(guidance) = &mut self.late_guidance {
            guidance.apply(&thread_id.to_string(), &mut messages);
        }
        if let Some(budget) = &self.time_budget {
            self.time_notices
                .entry(thread_id.to_string())
                .or_default()
                .apply(budget, &mut messages);
        }

        let no_room = |prompt: usize, budget: usize| {
            format!(
                "prompt (~{prompt} tokens) leaves no room for a response in this model's context \
                 (context {ctx} tokens, usable input budget {budget} tokens after reserving a minimal \
                 response); reduce context or raise the server's capacity \
                 [provider={provider} model={model}]",
                ctx = context_window.unwrap_or(0),
                provider = model.name(),
                model = model.model_name(),
            )
        };
        let input_budget =
            sven_model::budget::effective_input_budget(context_window, configured_max_output);
        if let Some(budget) = input_budget.filter(|&budget| estimate > budget) {
            let msg = no_room(estimate, budget);
            obs.emit(UiEvent::Error(msg.clone()));
            let _ = sink.emit(Event::LlmFailed { error: msg }).await;
            self.end_turn(obs);
            return;
        }
        // The response may ask for what this prompt actually leaves of the
        // window, sized from the server's count where there is one.
        let sizing = self
            .prompt_counts
            .sizing_estimate(&thread_id, &messages, estimate);
        let mut output_limit = limits.output_limit(context_window, configured_max_output, sizing);
        // A hosted endpoint that served this model's output cap has given the
        // limit a request carries; the room the prompt leaves only narrows it.
        // Left unsent, a gateway applies its own small default to the reply
        // (4096 at one), which a thinking model spends before it answers.
        // Only a local server, whose context ends a reply, is left to do so.
        if !model.is_local() && configured_max_output.is_some() {
            output_limit.is_room = false;
        }
        // The server's count can exceed the estimate the gate above used, and
        // then nothing is left: a request asking for no tokens is refused by
        // every server, so it fails here, saying why, instead.
        if output_limit.tokens == Some(0) {
            let msg = no_room(sizing, input_budget.unwrap_or(0));
            obs.emit(UiEvent::Error(msg.clone()));
            let _ = sink.emit(Event::LlmFailed { error: msg }).await;
            self.end_turn(obs);
            return;
        }

        // Build optional structured-output constraint.
        let mut response_format = if req.schema.is_null() {
            None
        } else {
            Some(ResponseFormat::JsonSchema {
                name: if req.schema_name.is_empty() {
                    "decision".to_string()
                } else {
                    req.schema_name.clone()
                },
                schema: req.schema.clone(),
                // The model layer sets it from the model's facts.
                strict: false,
            })
        };

        // What the served model holds a request to: strict tool schemas and
        // the level of its structured output (CON-3), settled in one place.
        model
            .model_facts()
            .apply_parts(&mut tool_schemas, &mut response_format);

        // Forward stream_turn's progress events onward while the stream runs.
        let (tx, mut rx) = mpsc::channel::<UiEvent>(256);
        let observed = self.segments.observe(&thread_id, &messages, &tool_schemas);
        if let Some((segment, cause, replaced)) = observed.rewrite {
            // Kept in the store too, beside the compactions: a conversation
            // that is exported from its store (a harness thread, a child)
            // rebuilds its served prompts from it.
            if let Ok(mut store) = self.store.lock() {
                store.record_rewrite(sven_vocab::RewriteRecord {
                    thread: thread_id.clone(),
                    segment,
                    cause,
                    replaced: replaced.clone(),
                });
            }
            obs.emit(UiEvent::ContextRewritten {
                segment,
                cause,
                replaced: replaced.map(Box::new),
            });
        }
        let served = observed.served;
        let obs_fwd = obs.clone();
        // stream_turn only knows about the model call it just made - it has
        // no memory of prior turns, so it always reports cache_read_total/
        // cache_write_total as 0 and leaves max_tokens/max_output_tokens
        // unset. TurnExecutor owns the per-thread session state that's
        // actually needed to fill these in for real: running cache totals
        // (accumulated here, across every turn on this thread) and the
        // model's static capacity (already resolved above as
        // context_window/configured_max_output).
        let cache_totals = Arc::clone(&self.cache_totals);
        let totals_thread_id = thread_id.clone();
        let catalog_context_window = context_window.unwrap_or(0);
        let catalog_max_output = configured_max_output.unwrap_or(0);
        let decisions = self.decisions.clone();
        let cache_usage = Arc::clone(&self.cache_usage);
        let prompt_counts = Arc::clone(&self.prompt_counts);
        let usage_gate = self.usage_gate.clone();
        let counted_thread = thread_id.clone();
        let counted_messages = limits::SentMessages::of(&messages);
        let rebuilds = std::mem::take(&mut self.rebuilds);
        // Teed copy of the assistant text streamed so far. `stream_turn`'s
        // own return value is unreachable on cancellation (its future is
        // dropped mid-poll by the `select!` below), so this is the only
        // place the partial text survives an abort. Deliberately text-only -
        // thinking deltas are not accumulated here, since they must never be
        // fed back into the conversation store as if they were the model's
        // actual reply.
        let partial_text = Arc::new(Mutex::new(String::new()));
        let partial_text_fwd = Arc::clone(&partial_text);
        // The store keeps each request's account beside the conversation it
        // belongs to, so a run's record survives a lagging observation stream.
        let request_store = Arc::clone(&self.store);
        let request_thread = thread_id.clone();
        let tools = Arc::clone(&self.tools);
        let forwarder = sven_rt::spawn(async move {
            let mut requests = sven_vocab::RequestFold::default();
            while let Some(mut ev) = rx.recv().await {
                if let UiEvent::TextDelta(delta) = &ev {
                    if let Ok(mut buf) = partial_text_fwd.lock() {
                        buf.push_str(delta);
                    }
                }
                // Observers are told of the tool that is called, as the gate
                // is (see `conclude_turn`), not of a server's name for it.
                if let UiEvent::ToolCallStarted(call) = &mut ev {
                    if let Some(name) = tools.offered_name(&call.name) {
                        call.name = name;
                    }
                }
                if let UiEvent::TokenUsage {
                    cache_read,
                    cache_write,
                    cache_read_total,
                    cache_write_total,
                    max_tokens,
                    max_output_tokens,
                    breakdown,
                    input,
                    ..
                } = &mut ev
                {
                    prompt_counts.record(
                        &counted_thread,
                        counted_messages,
                        u64::from(*input) + u64::from(*cache_read) + u64::from(*cache_write),
                    );
                    if let Some(breakdown) = breakdown {
                        if let Some(decisions) = &decisions {
                            notices::charge_decisions(decisions, breakdown);
                        }
                        breakdown.context_view.clone_from(&context_view);
                        breakdown.served = Some(served.clone());
                        if !rebuilds.is_empty() {
                            breakdown.cost = Some(sven_vocab::cost::CostRecord {
                                rebuilds: rebuilds.clone(),
                            });
                        }
                        // What this request read and wrote is what the cache
                        // is expected to hold for the next.
                        cache_usage
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .finished(cache_read.saturating_add(*cache_write));
                    }
                    (*cache_read_total, *cache_write_total) = notices::add_cache_totals(
                        &cache_totals,
                        &totals_thread_id,
                        (*cache_read, *cache_write),
                    );
                    *max_tokens = catalog_context_window as usize;
                    *max_output_tokens = catalog_max_output as usize;
                }
                if let (Some(gate), UiEvent::TokenUsage { .. }) = (&usage_gate, &ev) {
                    gate.record(&ev);
                }
                if let Some(request) = requests.observe(&ev) {
                    if let Ok(mut store) = request_store.lock() {
                        store.record_request(&request_thread, request);
                    }
                }
                obs_fwd.emit(ev);
            }
        });

        // Install a fresh cancel channel.
        let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
        *self.cancel_handle.lock().await = Some(cancel_tx);
        let mut cut_off = interrupted::RecordOnDrop::new(
            Arc::clone(&self.store),
            thread_id.clone(),
            Arc::clone(&partial_text),
            obs.clone(),
            self.machine_ends_turn,
        );

        building.finish(Outcome::Ok);
        let result = tokio::select! {
            biased;
            _ = cancel_rx => {
                // A caller that stops the run from outside says why; a
                // person's Ctrl+C does not.
                let reason = self
                    .store
                    .lock()
                    .ok()
                    .and_then(|mut store| store.take_stop_reason())
                    .unwrap_or_else(|| "turn cancelled by user".to_string());
                Err(anyhow::Error::new(AbortedError::by_user(reason)))
            }
            () = turn_deadline(limits.deadline) => {
                let secs = limits.deadline.map_or(0, |d| d.as_secs());
                Err(anyhow::Error::new(AbortedError::by_watchdog(format!(
                    "the turn reached its deadline of {secs} s"
                ))))
            }
            r = overflow::Request {
                messages,
                tools: tool_schemas,
                cache_key: Some(thread_id.clone()),
                response_format,
                output_limit,
                system_sections,
            }
            .stream_retrying_overflow(model.as_ref(), &limits, &self.trace, &tx, obs) => r,
        };

        // The request ended here, whatever its outcome: what follows handles
        // it, an abort included.
        cut_off.disarm();
        self.cancel_handle.lock().await.take();
        drop(tx);
        let _ = forwarder.await;
        notices::report_served_model_change(model.as_ref(), obs);

        // A deliberate abort (this cancel channel, or stream_turn's own
        // thinking-token/time watchdog) is reported as `UserCancelled` +
        // `Aborted`, never as `LlmFailed` + `Error` - see the "Cancellation"
        // module doc for why that distinction matters.
        if let Err(e) = &result {
            if let Some(aborted) = e.downcast_ref::<AbortedError>() {
                // Reasoning that repeated itself is dropped and the turn asked
                // again once, with a note why: a fresh attempt can take
                // another path, where ending the run loses all its work.
                if let Some(kind) = aborted.repetition {
                    if self.recovery.loop_retried.insert(thread_id.clone()) {
                        let note = match kind {
                            sven_turn::Repetition::Reasoning => LOOP_NOTE,
                            sven_turn::Repetition::ToolCall => TOOL_CALL_LOOP_NOTE,
                        };
                        obs.emit(UiEvent::Warning(format!("{aborted}; asking again once")));
                        append_messages(&self.store, &thread_id, vec![Message::user(note)]);
                        obs.emit(UiEvent::NoteFiled(note.to_string()));
                        req.instruction.clear();
                        req.delay_ms = None;
                        let retry = Effect::CallLlm {
                            request: req.to_value(),
                        };
                        return self.execute(retry, sink, obs).await;
                    }
                }
                let partial = partial_text.lock().map(|g| g.clone()).unwrap_or_default();
                // The abort still ends the turn as a cancel (see the module
                // docs), but a cut-off nobody asked for says why, as an error,
                // before it: a headless run then ends as a failure with its
                // reason instead of as a silent success. The cut reply is not
                // filed: the history holds only what the model finished, and
                // the request's record says what was sampled before the cut.
                if !aborted.by_user {
                    obs.emit(UiEvent::Error(aborted.to_string()));
                    replies::tell_watchdog(sink, &aborted.reason).await;
                }
                interrupted::record_cut(&self.store, &thread_id, &aborted.to_string(), obs);
                interrupted::report_cut(obs, partial, self.machine_ends_turn);
                let _ = sink.emit(Event::UserCancelled).await;
                return;
            }
        }

        let sent = compaction::Sent {
            output_budget: output_limit.tokens,
            plain_estimate: estimate,
            fit: recoverable,
        };
        if let Some(retry) = self
            .recover_turn(&mut req, &result, sent, model.as_ref(), obs)
            .await
        {
            return self.execute(retry, sink, obs).await;
        }

        let turn = match result {
            Ok(turn) => turn,
            Err(e) => {
                notices::file_sampling_refusal(&self.store, &e);
                let msg = replies::failure_text(&format!("{e:#}"));
                obs.emit(UiEvent::Error(msg.clone()));
                let _ = sink.emit(Event::LlmFailed { error: msg }).await;
                self.end_turn(obs);
                return;
            }
        };
        self.conclude_turn(
            turn,
            ConcludedTurn {
                thread_id,
                judged_by_harness,
                withheld_tools,
            },
            sink,
            obs,
        )
        .await;
    }
}
