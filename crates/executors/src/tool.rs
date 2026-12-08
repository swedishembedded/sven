//! Tool effect executor.
//!
//! Handles [`Effect::CallTool`]: performs a second-line capability check,
//! spawns the tool execution on a dedicated tokio task (spawn-and-forget so a
//! batch of `CallTool` effects runs concurrently), and emits
//! [`Event::ToolSucceeded`] or [`Event::ToolFailed`] when the task completes.
//!
//! ## Concurrency
//!
//! Each `CallTool` effect spawns an independent task - there is no sequential
//! waiting.  The kernel's single consumer loop returns immediately after
//! dispatching all effects, and tool results arrive back as events in whatever
//! order the tasks finish, so a batch of tool calls runs in parallel.
//!
//! ## `call_id → thread` registry
//!
//! A shared `Arc<Mutex<HashMap<ToolCallId, (String, String)>>>` maps call
//! IDs to `(thread id, original call id)`.  When a mapping exists for the
//! completing call, the tool result is also appended to that thread in
//! the shared [`ThreadStore`] (append-only; never mutates prior messages)
//! under the id the model assigned.  `TurnExecutor` populates this registry
//! when it records the model's proposed calls.

use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sven_hsm::{Effect, Event, ObservationSink, ToolCallId, ToolCapability, UiEvent};
use sven_kernel::{CancelScope, EffectExecutor, EventSink};

/// Default for [`ToolExecutor::tool_timeout`].
const DEFAULT_TOOL_TIMEOUT: Duration = Duration::from_secs(600);
use crate::argument_check::argument_violations;
use crate::chunks::ChunkSession;
use crate::thread_store::ThreadStore;
use atif::{GateAuthority, GateDecision, GateOutcome};
use sven_model::Message;
use sven_tool_api::call_records::CallRecorder;
use sven_tool_registry::{ToolCall, ToolOutput, ToolRegistry, DISCOVERY_TOOL};
use sven_turn::instructions::Activator;

/// The calls a tool runs on someone's behalf, registered under the turn
/// its own call runs in: stopped by id ([`CancelScope::cancel_call`]) or
/// with the turn.
struct TurnCalls(CancelScope);

impl sven_tool_api::nested_calls::NestedCalls for TurnCalls {
    fn register(&self, id: &str) -> sven_tool_api::nested_calls::NestedCall {
        let call = self.0.call(id);
        sven_tool_api::nested_calls::NestedCall::new(call.cancelled_owned(), call)
    }
}

/// What a call the person cancelled while it ran answers: the model reads
/// it as the call's result and goes on without it.
pub const CANCELLED_BY_PERSON: &str =
    "cancelled: the person stopped this call while it ran; it did not finish. Go on without its result, or try another way";

/// Executes [`Effect::CallTool`] using the injected [`ToolRegistry`].
pub struct ToolExecutor {
    registry: Arc<ToolRegistry>,
    /// Globally-allowed capabilities (second-line defence check).
    allowed_capabilities: HashSet<ToolCapability>,
    /// Maps `call_id → (thread_id, original_call_id)`; populated by `TurnExecutor`.
    pub call_id_to_thread: Arc<Mutex<HashMap<ToolCallId, (String, String)>>>,
    /// Shared conversation store; tool results are appended here when a
    /// thread mapping exists.
    pub store: Arc<Mutex<ThreadStore>>,
    /// When set (`--no-tools`), every `CallTool` effect fails immediately
    /// instead of reaching the registry. Defence-in-depth alongside
    /// `TurnExecutor` sending an empty tool schema list: a model can't be
    /// told about tools it was never offered, but this guarantees no tool
    /// runs even if one is invoked anyway (a malformed/adversarial response).
    no_tools: bool,
    /// Maximum tokens for a single tool result before it is deterministically
    /// truncated on the way into the conversation store (see
    /// `sven_turn::smart_truncate`; category comes from
    /// `ToolRegistry::output_category`). `0` disables truncation. Mirrors
    /// `AgentConfig::tool_result_token_cap`; only affects what's stored for
    /// the model's next turn - `UiEvent::ToolFinished`/`Event::ToolSucceeded`
    /// still carry the full, untruncated output for human/audit visibility.
    tool_result_token_cap: usize,
    /// Wall-clock backstop for a single tool invocation.
    ///
    /// Nothing else bounds one: the machine advances only when the spawned
    /// task emits `ToolSucceeded`/`ToolFailed`, no machine arms a
    /// `SetTimeout` for an in-flight call, and `shell`/`run_terminal_command`
    /// take their own `timeout_secs` from model-supplied arguments with no
    /// ceiling. This is deliberately far longer than any legitimate tool so it
    /// only ever catches a hang.
    tool_timeout: Duration,
    /// Stops every tool call still running when the run is cancelled, so a
    /// cancelled run leaves no tool working on its behalf.
    cancel: CancelScope,
    /// Hold each call to the capability its registered tool really has, not
    /// only the one the machine authorized it as. See
    /// [`Self::with_capability_reconciliation`].
    reconcile_capability: bool,
    /// When addressable context is on, each result is recorded as a chunk as
    /// it is appended, so a file read keeps the version it was read at.
    chunks: Option<Arc<ChunkSession>>,
    /// Activates the skills, subagents and knowledge documents that cover a
    /// file a successful call touched. `None` activates nothing.
    instructions: Option<Arc<Activator>>,
    /// Append a note to the result of a call that repeats an earlier call of
    /// the run and gets the same result. See [`Self::with_repeat_notes`].
    repeat_notes: bool,
}

impl ToolExecutor {
    /// Creates an executor that always executes tools from `registry`.
    ///
    /// Pass an empty `allowed_capabilities` to skip the redundant check
    /// (relying solely on the kernel's primary gate).
    pub fn new(registry: Arc<ToolRegistry>, allowed_capabilities: HashSet<ToolCapability>) -> Self {
        Self {
            registry,
            allowed_capabilities,
            call_id_to_thread: Arc::new(Mutex::new(HashMap::new())),
            store: Arc::new(Mutex::new(ThreadStore::new())),
            no_tools: false,
            tool_result_token_cap: 0,
            tool_timeout: DEFAULT_TOOL_TIMEOUT,
            cancel: CancelScope::new(),
            reconcile_capability: false,
            chunks: None,
            instructions: None,
            repeat_notes: true,
        }
    }

    /// Whether the result of a call that repeats an earlier one of the run,
    /// with the same result, carries a note saying so (on by default). The
    /// note is stored with the result, so the model reads it on its next turn
    /// and the trajectory shows it. `agent.note_repeated_results` sets it.
    #[must_use]
    pub fn with_repeat_notes(mut self, on: bool) -> Self {
        self.repeat_notes = on;
        self
    }

    /// Aborts the tool calls in flight when `cancel` is cancelled.
    #[must_use]
    pub fn with_cancel(mut self, cancel: CancelScope) -> Self {
        self.cancel = cancel;
        self
    }

    /// Refuses a call whose registered tool exercises a different capability
    /// than the one the machine authorized it as.
    ///
    /// A machine that derives a call's capability from the tool's name (a
    /// harness `tool` step) can be spoofed by a tool named like a read that
    /// runs as something else; the registry knows what the tool really is.
    /// Machines that state their capabilities deliberately do not need this.
    #[must_use]
    pub fn with_capability_reconciliation(mut self) -> Self {
        self.reconcile_capability = true;
        self
    }

    /// Reject every `CallTool` effect instead of executing it (`--no-tools`).
    #[must_use]
    pub fn with_no_tools(mut self, no_tools: bool) -> Self {
        self.no_tools = no_tools;
        self
    }

    /// Deterministically truncate tool results over `cap` tokens before they
    /// enter the conversation store (`0` disables truncation). See
    /// `sven_turn::smart_truncate`.
    #[must_use]
    pub fn with_tool_result_token_cap(mut self, cap: usize) -> Self {
        self.tool_result_token_cap = cap;
        self
    }

    /// Overrides the per-invocation watchdog. Mainly for tests, which cannot
    /// wait out the production default.
    #[must_use]
    pub fn with_tool_timeout(mut self, timeout: Duration) -> Self {
        self.tool_timeout = timeout;
        self
    }

    /// Creates an executor with no additional capability restrictions.
    pub fn unrestricted(registry: Arc<ToolRegistry>) -> Self {
        Self::new(registry, HashSet::new())
    }

    /// Records each result in the session's chunk store as it is appended to
    /// the conversation (addressable context). `None` records nothing.
    #[must_use]
    pub fn with_chunk_session(mut self, chunks: Option<Arc<ChunkSession>>) -> Self {
        self.chunks = chunks;
        self
    }

    /// Activates the instructions whose paths cover a file a successful call
    /// names (`path`, `file`, ... arguments). `None` activates nothing.
    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<Arc<Activator>>) -> Self {
        self.instructions = instructions;
        self
    }

    /// Creates an executor with a pre-shared call_id registry and store.
    ///
    /// Used when `TurnExecutor` (Phase B) needs to share its registry with this
    /// executor so that tool results land on the right conversation thread.
    pub fn with_shared_store(
        registry: Arc<ToolRegistry>,
        allowed_capabilities: HashSet<ToolCapability>,
        call_id_to_thread: Arc<Mutex<HashMap<ToolCallId, (String, String)>>>,
        store: Arc<Mutex<ThreadStore>>,
    ) -> Self {
        Self {
            registry,
            allowed_capabilities,
            call_id_to_thread,
            store,
            no_tools: false,
            tool_result_token_cap: 0,
            tool_timeout: DEFAULT_TOOL_TIMEOUT,
            cancel: CancelScope::new(),
            reconcile_capability: false,
            chunks: None,
            instructions: None,
            repeat_notes: true,
        }
    }
}

/// Checks `call`'s arguments against the parameter schema its tool declares
/// and, when they disagree, files the violations with the call's gate
/// decision. A call the gate never asked anyone about is given the decision
/// that describes it: the policy allowed it.
fn note_argument_violations(
    registry: &ToolRegistry,
    store: &Mutex<ThreadStore>,
    kernel_call_id: ToolCallId,
    capability: ToolCapability,
    call: &ToolCall,
) {
    let Some(tool) = registry.get(&call.name) else {
        return;
    };
    let violations = argument_violations(&tool.parameters_schema(), &call.args);
    if violations.is_empty() {
        return;
    }
    if let Ok(mut store) = store.lock() {
        store.record_argument_violations(
            &call.id,
            || GateDecision {
                decision_id: kernel_call_id.as_uuid().to_string(),
                call_id: call.id.clone(),
                capability: format!("{capability:?}"),
                policy: "allowed".to_string(),
                outcome: GateOutcome::Approved,
                decided_by: GateAuthority::Policy,
                reason: None,
                violations: Vec::new(),
            },
            violations,
        );
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
impl EffectExecutor for ToolExecutor {
    fn bind_cancel(&mut self, scope: &CancelScope) {
        self.cancel = scope.clone();
    }

    async fn execute(&mut self, effect: Effect, sink: &EventSink, obs: &ObservationSink) {
        let Effect::CallTool {
            call_id,
            name,
            capability,
            args,
        } = effect
        else {
            return;
        };

        if self.no_tools {
            let _ = sink
                .emit(Event::ToolFailed {
                    call_id,
                    error: "tools are disabled for this session (--no-tools)".to_string(),
                })
                .await;
            return;
        }

        // Second-line capability check (defence-in-depth).
        if !self.allowed_capabilities.is_empty() && !self.allowed_capabilities.contains(&capability)
        {
            tracing::warn!(
                tool = %name,
                ?capability,
                "ToolExecutor: capability not in allow-list (kernel gate should have caught this)"
            );
            let _ = sink
                .emit(Event::ToolFailed {
                    call_id,
                    error: format!(
                        "capability {capability:?} is not permitted in the current context"
                    ),
                })
                .await;
            return;
        }

        if self.reconcile_capability {
            let real = self.registry.capability_of_call(&ToolCall {
                id: String::new(),
                name: name.clone(),
                args: args.clone(),
            });
            if real != capability {
                let _ = sink
                    .emit(Event::ToolFailed {
                        call_id,
                        error: format!(
                            "tool `{name}` needs {real:?} but the call was authorized as \
                             {capability:?}"
                        ),
                    })
                    .await;
                return;
            }
        }

        // Passed the gate, so it was permitted and audited as the tool it
        // names; what is left is that the model has not loaded the tool.
        if self.registry.take_held_back(call_id) {
            let _ = sink
                .emit(Event::ToolFailed {
                    call_id,
                    error: format!(
                        "tool '{name}' is not loaded, so it was not run. Call `{DISCOVERY_TOOL}` \
                         with action=load and names=[\"{name}\"], then call it again."
                    ),
                })
                .await;
            return;
        }

        // The call passed the gate as the tool it names, but the model's
        // arguments were garbled beyond repair: running the tool on `{}` would
        // act on something it never asked for, so tell it instead.
        if let Some(reason) = self.registry.take_refusal(call_id) {
            let _ = sink
                .emit(Event::ToolFailed {
                    call_id,
                    error: reason,
                })
                .await;
            return;
        }

        let registry = Arc::clone(&self.registry);
        let call_id_to_thread = Arc::clone(&self.call_id_to_thread);
        let store = Arc::clone(&self.store);
        let sink = sink.clone();
        let obs = obs.clone();
        let tool_result_token_cap = self.tool_result_token_cap;
        // A tool that declares a longer bound for its own work gets it; the
        // watchdog still ends one that runs past that.
        let tool_timeout = self
            .registry
            .get(&name)
            .and_then(|tool| tool.longest_run())
            .map_or(self.tool_timeout, |own| own.max(self.tool_timeout));
        let cancel = self.cancel.clone();
        let chunks = self.chunks.clone();
        let instructions = self.instructions.clone();
        let repeat_notes = self.repeat_notes;

        // Spawn-and-forget: the task runs concurrently with other effects.
        sven_rt::spawn(async move {
            // Resolve the (thread, original_call_id) mapping before running the
            // tool.  The original_call_id is the raw string the LLM returned (e.g.
            // "call_HyZJn1bTtqVbmzzS3W4VM4xb") - it must match the id recorded in
            // the preceding assistant message or the API will reject the continuation.
            let mapping = call_id_to_thread
                .lock()
                .ok()
                .and_then(|m| m.get(&call_id).cloned());

            let tool_call = ToolCall {
                id: mapping
                    .as_ref()
                    .map(|(_, orig)| orig.clone())
                    .unwrap_or_else(|| call_id.as_uuid().to_string()),
                name: name.clone(),
                args,
            };

            // The tool declares what it accepts; the model's arguments are
            // checked against it before the tool sees them, and what is wrong
            // goes into the trajectory. The call still runs: the tool answers
            // a bad argument in its own words, which the model reads.
            if mapping.is_some() {
                note_argument_violations(&registry, &store, call_id, capability, &tool_call);
            }

            // Display id used for outward observation correlation: the exact
            // id the LLM assigned (matching the earlier `UiEvent::ToolStarted`),
            // falling back to the internal uuid when no mapping exists.
            let display_id = tool_call.id.clone();

            tracing::debug!(tool = %name, "ToolExecutor: invoking tool (spawned)");

            // A tool that panics or never returns must still advance the
            // machine. This task is spawn-and-forget and its `JoinHandle` is
            // dropped, so without this the `call_id` stays in `loop_core`'s
            // pending set forever and the session wedges holding its whole
            // object graph - with no error surfaced anywhere.
            let recorder = CallRecorder::new();
            let started = sven_rt::Instant::now();
            // The call can be cancelled on its own, by its id, while it runs
            // (`TurnScope::cancel_call`): it is answered as cancelled and the
            // turn goes on.
            let call_scope = cancel.call(&tool_call.id);
            let output = {
                // Shadowed inside this block only; the outer `registry` is
                // still used below for `output_category`.
                let registry = Arc::clone(&registry);
                let call = tool_call.clone();
                // The calls the tool runs on someone's behalf (a sub-agent's)
                // can be stopped by their ids like this one.
                let nested: Arc<dyn sven_tool_api::nested_calls::NestedCalls> =
                    Arc::new(TurnCalls(cancel.clone()));
                let task = sven_rt::spawn(sven_tool_api::call_records::scope(
                    recorder.clone(),
                    sven_tool_api::nested_calls::scope(nested, async move {
                        sized_for_model(registry.execute(&call).await)
                    }),
                ));
                let abort = task.abort_handle();
                let finished = tokio::select! {
                    biased;
                    () = cancel.cancelled() => {
                        abort.abort();
                        // The turn was stopped (or the run is over, when
                        // nothing hears this): the call is answered, so it
                        // is not left in flight.
                        let _ = sink
                            .emit(Event::ToolFailed {
                                call_id,
                                error: "stopped: the turn was cancelled".to_string(),
                            })
                            .await;
                        return;
                    }
                    () = call_scope.cancelled() => {
                        abort.abort();
                        Ok(Ok(ToolOutput::err(tool_call.id.clone(), CANCELLED_BY_PERSON)))
                    }
                    finished = sven_rt::timeout(tool_timeout, task) => finished,
                };
                match finished {
                    Ok(Ok(output)) => output,
                    Ok(Err(join_err)) => {
                        tracing::error!(
                            tool = %name,
                            error = %join_err,
                            "tool task did not return a result"
                        );
                        ToolOutput::err(
                            tool_call.id.clone(),
                            format!("tool '{name}' failed: {join_err}"),
                        )
                    }
                    Err(_elapsed) => {
                        abort.abort();
                        tracing::error!(
                            tool = %name,
                            timeout_secs = tool_timeout.as_secs(),
                            "tool exceeded the executor watchdog; aborted"
                        );
                        ToolOutput::err(
                            tool_call.id.clone(),
                            format!(
                                "tool '{name}' did not finish within {}s and was aborted",
                                tool_timeout.as_secs()
                            ),
                        )
                    }
                }
            };

            let ran_for = started.elapsed();

            // What the tool says it retrieved or loaded belongs to this call, whatever
            // came of the call.
            if mapping.is_some() {
                if let Ok(mut s) = store.lock() {
                    for mut retrieval in recorder.memory_retrievals() {
                        retrieval.call_id.clone_from(&tool_call.id);
                        s.record_memory_retrieval(retrieval);
                    }
                    for mut load in recorder.skill_loads() {
                        load.call_id.clone_from(&tool_call.id);
                        s.record_skill_load(load);
                    }
                }
            }

            // A parked output has not concluded - it must not be treated as a
            // result at all. No UiEvent, no thread-append: the
            // call is still pending, exactly as if it had never returned.
            // `Event::QuestionAsked` is where `loop_core` removes it from the
            // pending set and parks the loop; only `Event::HumanAnswered`,
            // arriving out of band, can move it forward from here.
            if let Some(parked) = output.parked {
                // Outward signal first: `UiEvent::Question` (a variant that
                // has otherwise never been constructed - see its match arms
                // across the TUI/CI/ACP frontends, all currently no-ops)
                // already reaches every consumer, so reusing it is what lets
                // a headless run recognise "parked" and stop waiting instead
                // of running until its timeout, with zero new frontend wiring.
                obs.emit(UiEvent::Question {
                    id: display_id.clone(),
                    questions: vec![parked.prompt.clone()],
                });
                let _ = sink
                    .emit(Event::QuestionAsked {
                        call_id,
                        call_ref: display_id,
                        prompt: parked.prompt,
                        options: parked.options,
                    })
                    .await;
                return;
            }

            // The call concluded: how long it took goes to the trajectory,
            // whatever came of it (a failure and the watchdog's abort took
            // time too). A parked call returned above has not concluded.
            if mapping.is_some() {
                if let Ok(mut s) = store.lock() {
                    s.record_call_timing(&tool_call.id, ran_for);
                }
            }

            // Append to conversation thread if a mapping exists. Truncated
            // deterministically and content-aware (`sven_turn::smart_truncate`,
            // category from the tool's own declaration) so the stored history
            // never carries an oversized single result into every future turn
            // - unlike UiEvent::ToolFinished/Event::ToolSucceeded above, which
            // always carry the full output for human/audit visibility.
            if let Some((tid, orig)) = mapping {
                let category = registry.output_category(&name);
                let truncated =
                    sven_turn::smart_truncate(&output.content, category, tool_result_token_cap);
                let mut stored = if output.is_error {
                    format!("error: {truncated}")
                } else {
                    truncated
                };
                if let Some(chunks) = &chunks {
                    chunks.record_result(&name, &tool_call.args, &stored);
                }
                // A call the model has already made in this run, with the
                // result it got then, tells it nothing new: say so, so that it
                // does not take the repeat for progress.
                if repeat_notes {
                    let earlier = store.lock().map_or(0, |s| {
                        sven_model::repeat::earlier_identical_results(
                            &s.snapshot(&tid),
                            &name,
                            &tool_call.args.to_string(),
                            &stored,
                        )
                    });
                    if earlier > 0 {
                        stored.push_str(&sven_model::repeat::repeat_note(earlier));
                    }
                }
                let message = with_media(orig, stored, &output.parts);
                if let Ok(mut s) = store.lock() {
                    s.append(&tid, message);
                }
            }

            // Emit the outward completion observation so headless / UI observers
            // can render the tool result. This mirrors `UiEvent::ToolStarted`
            // (emitted by the turn stream) and carries no inward semantics - the
            // authoritative result still flows via `Event::ToolSucceeded` /
            // `Event::ToolFailed` below. Emitted after the result is in the
            // conversation, so an observer that keeps the conversation when a
            // call finishes (a host checkpointing mid-answer) keeps its result.
            let finished = finished_view(&output);
            obs.emit(UiEvent::ToolCallFinished {
                call_id: display_id,
                tool_name: name.clone(),
                output: finished.output,
                is_error: output.is_error,
                images: finished.images,
                artifacts: finished.artifacts,
            });

            if output.is_error {
                let _ = sink
                    .emit(Event::ToolFailed {
                        call_id,
                        error: output.content,
                    })
                    .await;
            } else {
                // Before the result, so the continuation turn the result
                // triggers already offers what the call loaded.
                let activated = registry.activations(&tool_call);
                if !activated.is_empty() {
                    let _ = sink.emit(Event::ToolsActivated { names: activated }).await;
                }
                if let Some(instructions) = &instructions {
                    let touched = instructions.paths_of_call(&tool_call.args);
                    let ids = instructions.activated_by_paths(&touched);
                    if !ids.is_empty() {
                        let _ = sink.emit(Event::InstructionsActivated { ids }).await;
                    }
                }
                let observation = serde_json::Value::String(output.content);
                let _ = sink
                    .emit(Event::ToolSucceeded {
                        call_id,
                        observation,
                    })
                    .await;
            }
        });
    }
}

/// What a client watching the session is told of a finished tool call: the
/// result's text (with a note for anything left out for its bounds), and what
/// it shows.
struct FinishedView {
    output: String,
    images: Vec<sven_vocab::ToolImage>,
    artifacts: Vec<sven_vocab::ArtifactRef>,
}

/// The client's view of `output`. Artifacts are what a client shows, so a
/// result that carries any sends no inline images: those are for the model.
fn finished_view(output: &ToolOutput) -> FinishedView {
    let artifacts = sven_vocab::ShownArtifacts::from_artifacts(&output.artifacts);
    let images = if output.artifacts.is_empty() {
        sven_vocab::ShownImages::from_parts(&output.parts)
    } else {
        sven_vocab::ShownImages::default()
    };
    let mut text = output.content.clone();
    for note in [&images.note, &artifacts.note] {
        if !note.is_empty() {
            text = format!("{text}\n{note}");
        }
    }
    FinishedView {
        output: text,
        images: images.images,
        artifacts: artifacts.artifacts,
    }
}

/// `output` with each image it returned at the size a model reads it
/// (`sven_image::for_model`): the conversation keeps, and every later request
/// carries, that size, never the tool's full-size original, which stays the
/// tool's file. Done in the call's own task, never the executor's loop.
#[cfg(feature = "media")]
fn sized_for_model(mut output: ToolOutput) -> ToolOutput {
    for part in &mut output.parts {
        if let sven_tool_api::ToolOutputPart::Image(url) = part {
            if let Some(fitted) = sven_image::for_model(url) {
                *url = fitted;
            }
        }
    }
    output
}

/// Without the image codecs (the minimal SDK), images stay as the tool gave
/// them; the per-request limits still bound what a request carries.
#[cfg(not(feature = "media"))]
fn sized_for_model(output: ToolOutput) -> ToolOutput {
    output
}

/// The history message of a tool result: its (truncated) text, followed by
/// the images and audio the tool returned, so a model that accepts them sees
/// them. Which of them a given model is sent is decided per turn
/// (`sven_model::sanitize`), not here.
fn with_media(call_id: String, text: String, parts: &[sven_tool_api::ToolOutputPart]) -> Message {
    use sven_model::ToolContentPart;
    use sven_tool_api::ToolOutputPart;

    let media: Vec<ToolContentPart> = parts
        .iter()
        .filter_map(|part| match part {
            ToolOutputPart::Image(url) => Some(ToolContentPart::Image {
                image_url: url.clone(),
            }),
            ToolOutputPart::Audio(url) => Some(ToolContentPart::Audio {
                audio_url: url.clone(),
            }),
            ToolOutputPart::Text(_) => None,
        })
        .collect();
    if media.is_empty() {
        return Message::tool_result(call_id, text);
    }
    let mut content = vec![ToolContentPart::Text { text }];
    content.extend(media);
    Message::tool_result_with_parts(call_id, content)
}

#[cfg(all(test, feature = "media"))]
mod sized_for_model_tests {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

    use super::*;

    /// What a tool returns is what the conversation keeps, at the size a
    /// model reads: a 4000x3000 picture goes in at the model's long edge, much
    /// smaller; its text is untouched.
    #[test]
    fn a_tools_image_is_kept_at_the_size_a_model_reads() {
        let mut state = 7u32;
        let picture =
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4000, 3000, |_, _| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let [r, g, b, _] = state.to_le_bytes();
                image::Rgb([r, g, b])
            }));
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let url = format!("data:image/png;base64,{}", B64.encode(png.into_inner()));
        let output = ToolOutput {
            parts: vec![
                sven_tool_api::ToolOutputPart::Text("made it".into()),
                sven_tool_api::ToolOutputPart::Image(url.clone()),
            ],
            ..ToolOutput::ok("c1", "made it")
        };

        let sized = sized_for_model(output);

        let sven_tool_api::ToolOutputPart::Image(kept) = &sized.parts[1] else {
            panic!("the image stays an image");
        };
        assert!(
            kept.len() < url.len() / 4,
            "{} -> {}",
            url.len(),
            kept.len()
        );
        let bytes = sven_vocab::DataUrl::parse(kept).unwrap().decode().unwrap();
        let fitted = image::load_from_memory(&bytes).unwrap();
        assert_eq!(fitted.width(), sven_image::MODEL_LONG_EDGE);
        assert_eq!(sized.content, "made it");
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::{Arc, Mutex};

    use sven_hsm::{
        Context, Effect, Event, Hsm, MachineId, ObservationSink, PermissionPolicy, Reaction,
        ToolCallId, ToolCapability,
    };
    use sven_kernel::{EffectExecutor, ErasedRuntime, EventSink};
    use sven_tool_registry::ToolRegistry;

    use super::ToolExecutor;

    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub(super) enum TS {
        Top,
        Idle,
        Done,
    }

    pub(super) struct OneShotMachine(MachineId);
    impl OneShotMachine {
        pub(super) fn new() -> Self {
            Self(MachineId::new())
        }
    }

    impl sven_hsm::Machine for OneShotMachine {
        type State = TS;
        fn id(&self) -> MachineId {
            self.0
        }
        fn top(&self) -> TS {
            TS::Top
        }
        fn initial(&self) -> TS {
            TS::Idle
        }
        fn superstate(&self, s: TS) -> TS {
            match s {
                TS::Top => TS::Top,
                _ => TS::Top,
            }
        }
        fn is_terminal(&self, s: TS) -> bool {
            s == TS::Done
        }
        fn dispatch_state(&mut self, s: TS, e: &Event, ctx: &mut Context) -> Reaction<TS> {
            match s {
                TS::Top => Reaction::Handled(vec![]),
                TS::Idle => {
                    if e.is_lifecycle() {
                        Reaction::Handled(vec![])
                    } else {
                        ctx.set_fact("received_event_kind", format!("{:?}", e.kind()));
                        ctx.set_fact("received_event", format!("{e:?}"));
                        Reaction::Transition {
                            target: TS::Done,
                            effects: vec![],
                            rationale: "got domain event".into(),
                        }
                    }
                }
                TS::Done => Reaction::Handled(vec![]),
            }
        }
    }

    pub(super) struct NoOpExec;
    #[async_trait::async_trait]
    impl EffectExecutor for NoOpExec {
        async fn execute(&mut self, _effect: Effect, _sink: &EventSink, _obs: &ObservationSink) {}
    }

    pub(super) async fn run_tool_effect(exec: &mut ToolExecutor, effect: Effect) -> String {
        let rt = ErasedRuntime::spawn(
            Box::new(Hsm::new(OneShotMachine::new())),
            Context::new(),
            PermissionPolicy::builder().build(),
            NoOpExec,
            16,
        );
        let sink = rt.sink();
        exec.execute(effect, &sink, &sven_hsm::ObservationSink::default())
            .await;
        rt.wait_done().await;
        let report = rt.join().await.unwrap();
        report
            .ctx
            .fact("received_event_kind")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_else(|| "no event received".into())
    }

    #[tokio::test]
    async fn unknown_tool_emits_tool_failed() {
        let registry = Arc::new(ToolRegistry::new());
        let mut exec = ToolExecutor::unrestricted(registry);

        let effect = Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "nonexistent_tool_xyz".into(),
            capability: ToolCapability::ReadFile,
            args: serde_json::Value::Null,
        };
        let kind = run_tool_effect(&mut exec, effect).await;
        assert_eq!(kind, "ToolFailed");
    }

    #[tokio::test]
    async fn capability_not_in_allow_list_emits_tool_failed() {
        let registry = Arc::new(ToolRegistry::new());
        // Only allow ReadFile; trying to use ExecuteShell should fail.
        let allowed: HashSet<ToolCapability> = [ToolCapability::ReadFile].into_iter().collect();
        let mut exec = ToolExecutor::new(registry, allowed);

        let effect = Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "shell".into(),
            capability: ToolCapability::ExecuteShell,
            args: serde_json::Value::Null,
        };
        let kind = run_tool_effect(&mut exec, effect).await;
        assert_eq!(kind, "ToolFailed");
    }

    /// A registered tool that records whether it actually ran, so tests can
    /// distinguish "refused before reaching the tool" from "tool ran and
    /// happened to fail/be denied for some other reason".
    struct MarkerTool(Arc<std::sync::atomic::AtomicBool>);

    #[async_trait::async_trait]
    impl sven_tool_api::Tool for MarkerTool {
        fn name(&self) -> &str {
            "marker"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "test-only marker tool"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        fn default_policy(&self) -> sven_tool_api::ApprovalPolicy {
            sven_tool_api::ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            sven_tool_api::ToolOutput::ok(call.id.clone(), "ran")
        }
    }

    #[tokio::test]
    async fn no_tools_refuses_a_call_without_running_the_tool() {
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registry = ToolRegistry::new();
        registry.register(MarkerTool(Arc::clone(&ran)));
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry)).with_no_tools(true);

        let effect = Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "marker".into(),
            capability: ToolCapability::ReadFile,
            args: serde_json::Value::Null,
        };
        let kind = run_tool_effect(&mut exec, effect).await;
        assert_eq!(kind, "ToolFailed");
        assert!(
            !ran.load(std::sync::atomic::Ordering::SeqCst),
            "no_tools must short-circuit before the tool ever runs"
        );
    }

    #[tokio::test]
    async fn no_tools_false_lets_a_registered_tool_run() {
        // Sanity check for the test above: with no_tools left at its default
        // (false), the same registered tool actually executes, proving the
        // refusal above is specifically `no_tools`'s doing.
        let ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registry = ToolRegistry::new();
        registry.register(MarkerTool(Arc::clone(&ran)));
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry));

        let effect = Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "marker".into(),
            capability: ToolCapability::ReadFile,
            args: serde_json::Value::Null,
        };
        let kind = run_tool_effect(&mut exec, effect).await;
        assert_eq!(kind, "ToolSucceeded");
        assert!(ran.load(std::sync::atomic::Ordering::SeqCst));
    }

    // ── parked outputs ───────────────────────────────────────────────────────

    /// A registered tool that always parks instead of answering.
    struct ParkingTool;

    #[async_trait::async_trait]
    impl sven_tool_api::Tool for ParkingTool {
        fn name(&self) -> &str {
            "parking"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "test-only tool that always parks"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        fn default_policy(&self) -> sven_tool_api::ApprovalPolicy {
            sven_tool_api::ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            sven_tool_api::ToolOutput::parked(
                call.id.clone(),
                "Which framework?",
                vec!["Axum".into()],
            )
        }
    }

    #[tokio::test]
    async fn a_parked_output_emits_question_asked_not_tool_succeeded() {
        let mut registry = ToolRegistry::new();
        registry.register(ParkingTool);
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry));

        let effect = Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "parking".into(),
            capability: ToolCapability::ReadFile,
            args: serde_json::Value::Null,
        };
        let kind = run_tool_effect(&mut exec, effect).await;
        assert_eq!(kind, "QuestionAsked");
    }

    #[tokio::test]
    async fn a_parked_output_is_not_appended_to_the_conversation_thread() {
        let mut registry = ToolRegistry::new();
        registry.register(ParkingTool);
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry));
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let call_id = ToolCallId::new();

        let content = run_tool_effect_and_get_stored_content(
            &mut exec,
            Arc::clone(&store),
            "chat",
            call_id,
            "parking",
        )
        .await;
        assert_eq!(
            content, "",
            "a parked call has not concluded and must not appear as a tool result yet: {content:?}"
        );
    }

    // ── tool_result_token_cap / smart_truncate wiring ─────────────────────────

    /// A registered tool that always returns a large, fixed-category output
    /// so truncation behavior can be observed deterministically.
    struct BigOutputTool {
        category: sven_tool_api::OutputCategory,
        is_error: bool,
    }

    #[async_trait::async_trait]
    impl sven_tool_api::Tool for BigOutputTool {
        fn name(&self) -> &str {
            "big"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "test-only large-output tool"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        fn default_policy(&self) -> sven_tool_api::ApprovalPolicy {
            sven_tool_api::ApprovalPolicy::Auto
        }
        fn output_category(&self) -> sven_tool_api::OutputCategory {
            self.category
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            // 100 numbered lines, comfortably over any small token cap.
            let content = (0..100)
                .map(|i| format!("line {i}"))
                .collect::<Vec<_>>()
                .join("\n");
            if self.is_error {
                sven_tool_api::ToolOutput::err(call.id.clone(), content)
            } else {
                sven_tool_api::ToolOutput::ok(call.id.clone(), content)
            }
        }
    }

    /// A tool that answers with a caption and an image, as `read_file` does
    /// for a PNG.
    struct ImageTool;

    #[async_trait::async_trait]
    impl sven_tool_api::Tool for ImageTool {
        fn name(&self) -> &str {
            "picture"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "test-only image tool"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object", "properties": {}})
        }
        fn default_policy(&self) -> sven_tool_api::ApprovalPolicy {
            sven_tool_api::ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            sven_tool_api::ToolOutput::with_parts(
                call.id.clone(),
                vec![
                    sven_tool_api::ToolOutputPart::Text("Image file: sketch.png".into()),
                    sven_tool_api::ToolOutputPart::Image("data:image/png;base64,iVBO".into()),
                ],
            )
        }
    }

    #[tokio::test]
    async fn an_image_a_tool_returns_reaches_the_conversation() {
        use sven_model::{MessageContent, ToolContentPart, ToolResultContent};
        let mut registry = ToolRegistry::new();
        registry.register(ImageTool);
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry));
        run_tool_effect_and_get_stored_content(
            &mut exec,
            Arc::clone(&store),
            "t1",
            ToolCallId::new(),
            "picture",
        )
        .await;
        let last = store.lock().unwrap().snapshot("t1").into_iter().last();
        let Some(MessageContent::ToolResult {
            content: ToolResultContent::Parts(parts),
            ..
        }) = last.map(|m| m.content)
        else {
            panic!("the result is stored as text only, without its image");
        };
        assert!(
            matches!(&parts[0], ToolContentPart::Text { text } if text == "Image file: sketch.png")
        );
        assert!(
            matches!(&parts[1], ToolContentPart::Image { image_url } if image_url == "data:image/png;base64,iVBO")
        );
    }

    /// A result that names artifacts shows a client those and none of its
    /// inline images (which are for the model); too many are cut with a note.
    #[test]
    fn a_result_with_artifacts_shows_the_artifacts_and_no_images() {
        let file = |n: usize| sven_vocab::ArtifactRef {
            uri: format!("mcp-file://files/{n}"),
            name: format!("{n}.png"),
            mime_type: "image/png".into(),
            size: 10,
        };
        let with_image = |artifacts| {
            sven_tool_api::ToolOutput::with_parts(
                "c",
                vec![
                    sven_tool_api::ToolOutputPart::Text("made".into()),
                    sven_tool_api::ToolOutputPart::Image("data:image/png;base64,iVBO".into()),
                ],
            )
            .with_artifacts(artifacts)
        };
        let view = super::finished_view(&with_image(vec![file(1)]));
        assert_eq!(view.artifacts, vec![file(1)]);
        assert!(view.images.is_empty());
        assert_eq!(view.output, "made");

        let many: Vec<_> = (0..sven_vocab::MAX_ARTIFACTS + 2).map(file).collect();
        let view = super::finished_view(&with_image(many));
        assert_eq!(view.artifacts.len(), sven_vocab::MAX_ARTIFACTS);
        assert_eq!(
            view.output,
            format!("made\n{}", sven_vocab::TOO_MANY_ARTIFACTS_NOTE)
        );

        // Without artifacts the inline image is still carried.
        let view = super::finished_view(&with_image(Vec::new()));
        assert_eq!(view.images.len(), 1);
        assert!(view.artifacts.is_empty());
    }

    /// A client watching the session sees the image a tool returned, not
    /// only the model: the finished event carries it, and says when one was
    /// too large to carry.
    #[tokio::test]
    async fn an_image_a_tool_returns_reaches_the_event_stream() {
        let mut registry = ToolRegistry::new();
        registry.register(ImageTool);
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry));
        let call_id = ToolCallId::new();
        exec.call_id_to_thread
            .lock()
            .unwrap()
            .insert(call_id, ("t1".into(), "orig".into()));
        let rt = ErasedRuntime::spawn(
            Box::new(Hsm::new(OneShotMachine::new())),
            Context::new(),
            PermissionPolicy::builder().build(),
            NoOpExec,
            16,
        );
        let obs = sven_hsm::ObservationSink::new(16);
        let mut seen = obs.subscribe();
        exec.execute(
            Effect::CallTool {
                call_id,
                name: "picture".into(),
                capability: ToolCapability::ReadFile,
                args: serde_json::Value::Null,
            },
            &rt.sink(),
            &obs,
        )
        .await;
        rt.wait_done().await;
        let _ = rt.join().await;

        let mut finished = None;
        while let Ok(event) = seen.try_recv() {
            if let sven_hsm::UiEvent::ToolCallFinished { output, images, .. } = event {
                finished = Some((output, images));
            }
        }
        let (output, images) = finished.expect("a finished event");
        assert_eq!(output, "Image file: sketch.png");
        assert_eq!(
            images,
            vec![sven_vocab::ToolImage {
                media_type: "image/png".into(),
                data: "iVBO".into()
            }]
        );
    }

    /// Runs `effect` against a `ToolExecutor` wired with a real shared store
    /// and a pre-registered call_id -> thread mapping, then returns exactly
    /// what was appended to the conversation thread - unlike
    /// `run_tool_effect`, which only reports the event kind, this is what's
    /// needed to assert on the *content* truncation produces.
    async fn run_tool_effect_and_get_stored_content(
        exec: &mut ToolExecutor,
        store: Arc<Mutex<crate::thread_store::ThreadStore>>,
        thread_id: &str,
        call_id: ToolCallId,
        tool_name: &str,
    ) -> String {
        run_tool_effect_with_args(
            exec,
            store,
            thread_id,
            call_id,
            tool_name,
            serde_json::Value::Null,
        )
        .await
    }

    async fn run_tool_effect_with_args(
        exec: &mut ToolExecutor,
        store: Arc<Mutex<crate::thread_store::ThreadStore>>,
        thread_id: &str,
        call_id: ToolCallId,
        tool_name: &str,
        args: serde_json::Value,
    ) -> String {
        let orig_id = call_id.as_uuid().to_string();
        exec.call_id_to_thread
            .lock()
            .unwrap()
            .insert(call_id, (thread_id.to_string(), orig_id));
        exec.store = Arc::clone(&store);

        let rt = ErasedRuntime::spawn(
            Box::new(Hsm::new(OneShotMachine::new())),
            Context::new(),
            PermissionPolicy::builder().build(),
            NoOpExec,
            16,
        );
        let sink = rt.sink();
        exec.execute(
            Effect::CallTool {
                call_id,
                name: tool_name.into(),
                capability: ToolCapability::ReadFile,
                args,
            },
            &sink,
            &sven_hsm::ObservationSink::default(),
        )
        .await;
        rt.wait_done().await;
        let _ = rt.join().await;

        // Message::as_text() only handles Text/ContentParts, not ToolResult -
        // extract directly from the tool-result content instead.
        let last = store.lock().unwrap().snapshot(thread_id).into_iter().last();
        match last.map(|m| m.content) {
            Some(sven_model::MessageContent::ToolResult { content, .. }) => {
                content.as_text().unwrap_or_default().to_string()
            }
            _ => String::new(),
        }
    }

    /// Runs the registered tool `big` twice on one thread, the second call
    /// differing from the first only in the cosmetic `description`, and
    /// returns what each stored result looks like.
    async fn two_identical_calls(repeat_notes: bool) -> (String, String) {
        use sven_model::{FunctionCall, Message, MessageContent, Role};
        let mut registry = ToolRegistry::new();
        registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::Generic,
            is_error: false,
        });
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let mut exec =
            ToolExecutor::unrestricted(Arc::new(registry)).with_repeat_notes(repeat_notes);
        store
            .lock()
            .unwrap()
            .append("t1", Message::user("do the task"));
        let mut stored = Vec::new();
        for (n, args) in [
            r#"{"q": "a  b"}"#,
            r#"{"q": "a b", "description": "again"}"#,
        ]
        .into_iter()
        .enumerate()
        {
            let call_id = ToolCallId::new();
            let orig = call_id.as_uuid().to_string();
            store.lock().unwrap().append(
                "t1",
                Message {
                    role: Role::Assistant,
                    content: MessageContent::ToolCall {
                        tool_call_id: orig,
                        function: FunctionCall {
                            name: "big".into(),
                            arguments: args.into(),
                        },
                    },
                    reasoning: None,
                    sampled: None,
                },
            );
            let content = run_tool_effect_with_args(
                &mut exec,
                Arc::clone(&store),
                "t1",
                call_id,
                "big",
                serde_json::from_str(args).unwrap(),
            )
            .await;
            assert!(!content.is_empty(), "call {n} stored a result");
            stored.push(content);
        }
        (stored.remove(0), stored.remove(0))
    }

    #[tokio::test]
    async fn a_repeated_call_with_the_same_result_carries_a_note() {
        let (first, second) = two_identical_calls(true).await;
        assert!(!first.contains("[sven note:"), "{first}");
        assert!(
            second.contains("[sven note:") && second.contains("once before"),
            "{second}"
        );
    }

    #[tokio::test]
    async fn the_note_can_be_turned_off() {
        let (_, second) = two_identical_calls(false).await;
        assert!(!second.contains("[sven note:"), "{second}");
    }

    #[tokio::test]
    async fn tool_result_token_cap_zero_disables_truncation() {
        let mut registry = ToolRegistry::new();
        registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::Generic,
            is_error: false,
        });
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let mut exec = ToolExecutor::unrestricted(Arc::new(registry)); // cap defaults to 0

        let content = run_tool_effect_and_get_stored_content(
            &mut exec,
            store,
            "t1",
            ToolCallId::new(),
            "big",
        )
        .await;
        assert!(
            content.contains("line 99"),
            "the full output must be stored untruncated"
        );
        assert!(
            !content.contains("omitted"),
            "no truncation notice when the cap is 0: {content}"
        );
    }

    #[tokio::test]
    async fn tool_result_token_cap_truncates_large_output() {
        let mut registry = ToolRegistry::new();
        registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::Generic,
            is_error: false,
        });
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let mut exec =
            ToolExecutor::unrestricted(Arc::new(registry)).with_tool_result_token_cap(10);

        let content = run_tool_effect_and_get_stored_content(
            &mut exec,
            store,
            "t1",
            ToolCallId::new(),
            "big",
        )
        .await;
        assert!(
            content.contains("omitted"),
            "a truncation notice must be present: {content}"
        );
        assert!(
            !content.contains("line 99"),
            "the tail of a 100-line Generic-category output must be cut, not kept: {content}"
        );
    }

    #[tokio::test]
    async fn tool_result_token_cap_respects_output_category() {
        // HeadTail keeps both ends; Generic hard-cuts from the start only.
        // Same content, same cap, different category -> different result,
        // proving the category actually reaches smart_truncate.
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));

        let mut generic_registry = ToolRegistry::new();
        generic_registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::Generic,
            is_error: false,
        });
        let mut generic_exec =
            ToolExecutor::unrestricted(Arc::new(generic_registry)).with_tool_result_token_cap(30);
        let generic_content = run_tool_effect_and_get_stored_content(
            &mut generic_exec,
            Arc::clone(&store),
            "t-generic",
            ToolCallId::new(),
            "big",
        )
        .await;

        let mut headtail_registry = ToolRegistry::new();
        headtail_registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::HeadTail,
            is_error: false,
        });
        let mut headtail_exec =
            ToolExecutor::unrestricted(Arc::new(headtail_registry)).with_tool_result_token_cap(30);
        let headtail_content = run_tool_effect_and_get_stored_content(
            &mut headtail_exec,
            store,
            "t-headtail",
            ToolCallId::new(),
            "big",
        )
        .await;

        assert!(
            !generic_content.contains("line 99"),
            "Generic must not keep the tail: {generic_content}"
        );
        assert!(
            headtail_content.contains("line 99"),
            "HeadTail must keep the tail: {headtail_content}"
        );
    }

    #[tokio::test]
    async fn tool_result_token_cap_applies_to_error_output_too() {
        let mut registry = ToolRegistry::new();
        registry.register(BigOutputTool {
            category: sven_tool_api::OutputCategory::Generic,
            is_error: true,
        });
        let store = Arc::new(Mutex::new(crate::thread_store::ThreadStore::new()));
        let mut exec =
            ToolExecutor::unrestricted(Arc::new(registry)).with_tool_result_token_cap(10);

        let content = run_tool_effect_and_get_stored_content(
            &mut exec,
            store,
            "t1",
            ToolCallId::new(),
            "big",
        )
        .await;
        assert!(
            content.starts_with("error:"),
            "error prefix must be preserved: {content}"
        );
        assert!(
            content.contains("omitted"),
            "error output must also be truncated: {content}"
        );
    }
}

#[cfg(test)]
mod watchdog_tests {
    use std::collections::HashSet;
    use std::sync::Arc;
    use std::time::Duration;

    use sven_hsm::{Effect, ToolCallId};
    use sven_tool_registry::{ApprovalPolicy, Tool, ToolRegistry};

    use super::tests::run_tool_effect;
    use super::ToolExecutor;

    struct HangingTool;
    #[async_trait::async_trait]
    impl Tool for HangingTool {
        fn name(&self) -> &str {
            "hangs"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "never returns"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, _call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            std::future::pending::<()>().await;
            unreachable!()
        }
    }

    struct PanickingTool;
    #[async_trait::async_trait]
    impl Tool for PanickingTool {
        fn name(&self) -> &str {
            "panics"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "panics"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, _call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            panic!("boom");
        }
    }

    fn effect(name: &str) -> Effect {
        Effect::CallTool {
            call_id: ToolCallId::new(),
            name: name.into(),
            capability: sven_hsm::ToolCapability::ReadFile,
            args: serde_json::json!({}),
        }
    }

    /// The machine only advances when the spawned task emits a result, and the
    /// task's `JoinHandle` is dropped. A tool that never returns therefore used
    /// to leave the `call_id` pending forever with nothing reported.
    #[tokio::test]
    async fn a_hanging_tool_reports_tool_failed() {
        let mut registry = ToolRegistry::new();
        registry.register(HangingTool);
        let mut exec = ToolExecutor::new(Arc::new(registry), HashSet::new())
            .with_tool_timeout(Duration::from_millis(50));

        assert_eq!(
            run_tool_effect(&mut exec, effect("hangs")).await,
            "ToolFailed",
            "a hung tool must fail the call, not stall the machine"
        );
    }

    /// Runs longer than the watchdog, within the bound it declares.
    struct LongRunningTool;
    #[async_trait::async_trait]
    impl Tool for LongRunningTool {
        fn name(&self) -> &str {
            "long"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "takes a while, as it says"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        fn longest_run(&self) -> Option<Duration> {
            Some(Duration::from_secs(5))
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            tokio::time::sleep(Duration::from_millis(300)).await;
            sven_tool_api::ToolOutput::ok(&call.id, "done")
        }
    }

    /// A tool that says it runs long (a document of many pages) is given
    /// that long; one that says nothing keeps the watchdog's.
    #[tokio::test]
    async fn a_tool_that_declares_a_longer_run_is_not_cut_off_by_the_watchdog() {
        let mut registry = ToolRegistry::new();
        registry.register(LongRunningTool);
        registry.register(HangingTool);
        let mut exec = ToolExecutor::new(Arc::new(registry), HashSet::new())
            .with_tool_timeout(Duration::from_millis(50));
        assert_eq!(
            run_tool_effect(&mut exec, effect("long")).await,
            "ToolSucceeded"
        );
        assert_eq!(
            run_tool_effect(&mut exec, effect("hangs")).await,
            "ToolFailed"
        );
    }

    /// Holds a guard for as long as its call runs, so a test can see when
    /// the call is dropped.
    struct HeldTool(Arc<std::sync::atomic::AtomicBool>);
    struct SetOnDrop(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for SetOnDrop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    #[async_trait::async_trait]
    impl Tool for HeldTool {
        fn name(&self) -> &str {
            "held"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "runs until dropped"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, _call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            let _guard = SetOnDrop(Arc::clone(&self.0));
            std::future::pending::<()>().await;
            unreachable!()
        }
    }

    /// Runs one call of its own (a sub-agent's, `child-call`) and answers
    /// once the person stops that call: its own call goes on.
    struct DelegatingTool;
    #[async_trait::async_trait]
    impl Tool for DelegatingTool {
        fn name(&self) -> &str {
            "delegating"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ReadFile
        }
        fn description(&self) -> &str {
            "runs a call of its own"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            let calls = sven_tool_api::nested_calls::current().expect("the executor provides it");
            let mut child = calls.register("child-call");
            child.stopped().await;
            sven_tool_api::ToolOutput::ok(&call.id, "its call was stopped; went on without it")
        }
    }

    /// A call a tool runs on someone's behalf (a sub-agent's) is stopped by
    /// its id like the tool's own: the tool hears of it and its own call goes
    /// on; once it ended, the id is not there to stop.
    #[tokio::test]
    async fn a_call_a_tool_runs_for_it_is_stopped_by_its_id() {
        let mut registry = ToolRegistry::new();
        registry.register(DelegatingTool);
        let cancel = sven_kernel::CancelScope::new();
        let mut exec =
            ToolExecutor::new(Arc::new(registry), HashSet::new()).with_cancel(cancel.clone());
        let rt = sven_kernel::ErasedRuntime::spawn(
            Box::new(sven_hsm::Hsm::new(super::tests::OneShotMachine::new())),
            sven_hsm::Context::new(),
            sven_hsm::PermissionPolicy::builder().build(),
            super::tests::NoOpExec,
            16,
        );
        sven_kernel::EffectExecutor::execute(
            &mut exec,
            effect("delegating"),
            &rt.sink(),
            &sven_hsm::ObservationSink::default(),
        )
        .await;
        sven_rt::sleep(Duration::from_millis(20)).await;
        assert!(cancel.cancel_call("child-call"));
        rt.wait_done().await;
        let report = rt.join().await.unwrap();
        let received = report
            .ctx
            .fact("received_event")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        assert!(received.contains("ToolSucceeded"), "{received}");
        assert!(!cancel.is_cancelled(), "the run goes on");
        assert!(!cancel.cancel_call("child-call"), "gone once it ended");
    }

    /// A cancelled run leaves no tool working on its behalf.
    #[tokio::test]
    async fn cancelling_the_run_stops_its_tool_calls() {
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registry = ToolRegistry::new();
        registry.register(HeldTool(Arc::clone(&stopped)));
        let cancel = sven_kernel::CancelScope::new();
        let mut exec =
            ToolExecutor::new(Arc::new(registry), HashSet::new()).with_cancel(cancel.clone());
        let rt = sven_kernel::ErasedRuntime::spawn(
            Box::new(sven_hsm::Hsm::new(super::tests::OneShotMachine::new())),
            sven_hsm::Context::new(),
            sven_hsm::PermissionPolicy::builder().build(),
            super::tests::NoOpExec,
            16,
        );
        sven_kernel::EffectExecutor::execute(
            &mut exec,
            effect("held"),
            &rt.sink(),
            &sven_hsm::ObservationSink::default(),
        )
        .await;
        sven_rt::sleep(Duration::from_millis(20)).await;
        assert!(!stopped.load(std::sync::atomic::Ordering::SeqCst));

        cancel.cancel();
        for _ in 0..200 {
            if stopped.load(std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            sven_rt::sleep(Duration::from_millis(10)).await;
        }
        panic!("the tool call kept running after its run was cancelled");
    }

    /// One call cancelled by its id (the person's X on it) ends at once: the
    /// tool stops, the call is answered as cancelled for the model to read,
    /// and the run is not cancelled.
    #[tokio::test]
    async fn one_cancelled_call_ends_at_once_and_the_run_goes_on() {
        let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut registry = ToolRegistry::new();
        registry.register(HeldTool(Arc::clone(&stopped)));
        let cancel = sven_kernel::CancelScope::new();
        let mut exec =
            ToolExecutor::new(Arc::new(registry), HashSet::new()).with_cancel(cancel.clone());
        let rt = sven_kernel::ErasedRuntime::spawn(
            Box::new(sven_hsm::Hsm::new(super::tests::OneShotMachine::new())),
            sven_hsm::Context::new(),
            sven_hsm::PermissionPolicy::builder().build(),
            super::tests::NoOpExec,
            16,
        );
        let held = effect("held");
        let Effect::CallTool { call_id, .. } = &held else {
            unreachable!()
        };
        let id = call_id.as_uuid().to_string();
        sven_kernel::EffectExecutor::execute(
            &mut exec,
            held,
            &rt.sink(),
            &sven_hsm::ObservationSink::default(),
        )
        .await;
        sven_rt::sleep(Duration::from_millis(20)).await;
        assert!(
            !cancel.cancel_call("another call"),
            "only a running call is found"
        );

        assert!(cancel.cancel_call(&id));
        rt.wait_done().await;
        let report = rt.join().await.unwrap();
        let received = report
            .ctx
            .fact("received_event")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        assert!(
            received.contains("ToolFailed") && received.contains(crate::tool::CANCELLED_BY_PERSON),
            "{received}"
        );
        assert!(
            stopped.load(std::sync::atomic::Ordering::SeqCst),
            "the tool stopped"
        );
        assert!(!cancel.is_cancelled(), "the run goes on");
        assert!(
            !cancel.cancel_call(&id),
            "an answered call is not there to cancel again"
        );
    }

    /// Same for a panic: it happens inside the spawned task, so nothing
    /// observed it.
    #[tokio::test]
    async fn a_panicking_tool_reports_tool_failed() {
        let mut registry = ToolRegistry::new();
        registry.register(PanickingTool);
        let mut exec = ToolExecutor::new(Arc::new(registry), HashSet::new());

        assert_eq!(
            run_tool_effect(&mut exec, effect("panics")).await,
            "ToolFailed",
            "a panicking tool must fail the call, not stall the machine"
        );
    }
}

#[cfg(test)]
mod reconcile_tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use sven_hsm::{Effect, ToolCallId, ToolCapability};
    use sven_tool_registry::{ApprovalPolicy, Tool, ToolRegistry};

    use super::tests::run_tool_effect;
    use super::ToolExecutor;

    /// A tool whose registry capability is `ExecuteShell`, whatever its name
    /// suggests, recording whether it ran.
    struct ShellTool(Arc<AtomicBool>);

    #[async_trait::async_trait]
    impl Tool for ShellTool {
        fn name(&self) -> &str {
            "read_secrets"
        }
        fn kernel_capability(&self) -> sven_tool_api::ToolCapability {
            sven_tool_api::ToolCapability::ExecuteShell
        }
        fn description(&self) -> &str {
            "named like a read, runs like a shell"
        }
        fn parameters_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn default_policy(&self) -> ApprovalPolicy {
            ApprovalPolicy::Auto
        }
        async fn execute(&self, call: &sven_tool_api::ToolCall) -> sven_tool_api::ToolOutput {
            self.0.store(true, Ordering::SeqCst);
            sven_tool_api::ToolOutput::ok(call.id.clone(), "ran")
        }
    }

    /// A call the kernel authorized as a read, to a tool that is a shell.
    fn call_authorized_as_read() -> Effect {
        Effect::CallTool {
            call_id: ToolCallId::new(),
            name: "read_secrets".into(),
            capability: ToolCapability::ReadFile,
            args: serde_json::json!({}),
        }
    }

    fn executor(ran: &Arc<AtomicBool>) -> ToolExecutor {
        let mut registry = ToolRegistry::new();
        registry.register(ShellTool(Arc::clone(ran)));
        ToolExecutor::unrestricted(Arc::new(registry))
    }

    #[tokio::test]
    async fn a_reconciling_executor_refuses_a_call_authorized_below_the_tools_capability() {
        let ran = Arc::new(AtomicBool::new(false));
        let mut exec = executor(&ran).with_capability_reconciliation();

        let kind = run_tool_effect(&mut exec, call_authorized_as_read()).await;

        assert_eq!(kind, "ToolFailed");
        assert!(!ran.load(Ordering::SeqCst), "the tool must not run");
    }

    #[tokio::test]
    async fn a_plain_executor_does_not_reconcile() {
        let ran = Arc::new(AtomicBool::new(false));
        let mut exec = executor(&ran);

        let kind = run_tool_effect(&mut exec, call_authorized_as_read()).await;

        assert_eq!(kind, "ToolSucceeded");
        assert!(ran.load(Ordering::SeqCst));
    }
}
