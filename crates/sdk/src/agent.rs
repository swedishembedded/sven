// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! One agent: a conversation, its kernel state, and the engine it borrows.

use schemars::JsonSchema;
use serde::de::DeserializeOwned;
use serde::Serialize;
use sven_bootstrap::RuntimeContext;
use sven_hsm::{Event, InternalEvent};
use sven_model::Message;
use sven_session_model::reduce_history;
use sven_vocab::SessionEvent;
use tokio::sync::broadcast;

use std::sync::Arc;
use std::time::Duration;

use sven_machines::machines::loop_core::MAX_ROUNDS_REACHED_FACT;

use crate::engine::Engine;
use crate::error::CallError;
use crate::events::{EventStream, RunEvent, EVENT_CAPACITY};
use crate::gates::{GateHandler, HumanGate};
use crate::meter::Meter;
use crate::method::{Method, Strategy};
use crate::run::{Approval, Decision, Question, RunConclusion, RunId, RunOptions, RunOutcome};
use crate::run_support::{
    parse_candidate, stop, Entry, TurnOptions, BUDGET_REACHED, DEADLINE_REACHED,
};
use crate::session::{answer_gates, project_context, SessionParts};
use crate::state::AgentState;

mod capture;
mod drive;
mod export;
mod journal;
mod turns;

/// A live agent: a conversation in progress against an [`Engine`].
///
/// Cheap to create and cheap to drop. Everything expensive belongs to the
/// engine; everything durable belongs to the [`AgentState`] this can be
/// suspended into. A service typically creates one per request, advances it by
/// a step, and puts it back.
pub struct Agent {
    engine: Engine,
    state: AgentState,
    events: broadcast::Sender<RunEvent>,
    /// This agent's own gate handler, which takes the place of the engine's.
    gates: Option<GateHandler>,
    /// Where the trajectory is being written as the run happens, if anywhere.
    /// See [`Agent::journal_to`].
    journal: Option<journal::Journal>,
    /// This agent's own memory tool (see [`Agent::with_memory`]); it takes the
    /// place of one of the same name that the engine registers.
    memory_tool: Option<Arc<dyn sven_tool_api::Tool>>,
    /// The commands it runs in the background (`shell` with `background`).
    /// Each turn builds its tools afresh; the jobs are the agent's, so they
    /// run on between turns and end when it is dropped.
    jobs: Arc<sven_tool_api::jobs::JobTable>,
    /// Where the calls of the loop that drives this agent are answered
    /// (see [`Agent::drive_with`]).
    desk: Option<Arc<sven_harness_runtime::LoopDesk>>,
}

impl Agent {
    pub(crate) fn new(engine: Engine, state: AgentState) -> Self {
        let (events, _) = broadcast::channel(EVENT_CAPACITY);
        Self {
            engine,
            state,
            events,
            gates: None,
            journal: None,
            memory_tool: None,
            jobs: Arc::new(sven_tool_api::jobs::JobTable::new()),
            desk: None,
        }
    }

    pub(crate) fn set_memory_tool(&mut self, tool: Arc<dyn sven_tool_api::Tool>) {
        self.memory_tool = Some(tool);
    }

    /// The tools this agent's runs register on top of the built-in set: the
    /// engine's, then the agent's own memory.
    fn extra_tools(&self) -> Vec<Arc<dyn sven_tool_api::Tool>> {
        let mut tools = self.engine.tools();
        tools.extend(self.memory_tool.clone());
        tools
    }

    /// Subscribes to everything this agent emits while it works.
    ///
    /// The same [`SessionEvent`] values the TUI and the headless runner
    /// consume, so a custom surface renders progress without reaching into any
    /// kernel crate - each with the [`RunId`] of the run it belongs to and a
    /// sequence number that only grows over the life of the agent. The
    /// subscriber that falls behind is told how many events it missed. See
    /// [`EventStream`]. Subscribe before calling [`Agent::send`]; a stream
    /// created afterwards sees only what is still buffered.
    #[must_use]
    pub fn events(&self) -> EventStream {
        EventStream::new(self.events.subscribe())
    }

    /// Answers this agent's human gates with `handler` instead of the engine's
    /// ([`EngineBuilder::human_gates`](crate::EngineBuilder::human_gates)), so
    /// the host that serves several agents on one engine routes each gate to
    /// the session it belongs to. The handler applies to every later run of
    /// this agent, and is not part of its [`AgentState`]: a resumed agent gets
    /// its handler again.
    #[must_use]
    pub fn with_human_gates(mut self, handler: impl Fn(HumanGate) + Send + Sync + 'static) -> Self {
        self.gates = Some(Arc::new(handler));
        self
    }

    /// The approval this agent is parked on, if its last run ended
    /// [`RunConclusion::Waiting`] on one. See [`AgentState::pending_approval`].
    #[must_use]
    pub fn pending_approval(&self) -> Option<Approval> {
        self.state.pending_approval()
    }

    /// The agent's current state, including its history.
    #[must_use]
    pub fn state(&self) -> &AgentState {
        &self.state
    }

    /// Suspends the agent, yielding the state needed to resume it later.
    #[must_use]
    pub fn suspend(self) -> AgentState {
        self.state
    }

    /// Calls a model-driven method with typed input and a validated result.
    ///
    /// The model call, the schema it is constrained by, and any correction
    /// attempts all happen behind this boundary. The caller sees a value of
    /// `T` or an explicit failure.
    ///
    /// The call is folded into this agent's history, so an agent used for
    /// several calls accumulates context across them. For a one-off call that
    /// should carry no history, use [`Engine::call`](crate::Engine::call).
    ///
    /// # Errors
    ///
    /// - [`CallError::Invalid`] if no answer could be read as `T` within the
    ///   method's repair budget.
    /// - [`CallError::Postcondition`] if answers were well-formed but kept
    ///   breaking the method's invariant.
    /// - [`CallError::Precondition`] if the input cannot be serialized.
    /// - [`CallError::Infrastructure`] if the kernel or provider failed -
    ///   never reported as a model mistake.
    pub async fn call<I, T>(&mut self, method: &Method<T>, input: &I) -> Result<T, CallError>
    where
        I: Serialize + ?Sized,
        T: DeserializeOwned + JsonSchema,
    {
        self.call_with(method, input, RunOptions::default()).await
    }

    /// [`Self::call`] within `bounds`. The bounds cover the whole call: the
    /// deadline and the output-token budget are shared by every correction
    /// attempt, and cancelling stops whichever attempt is running.
    ///
    /// # Errors
    ///
    /// As [`Self::call`], and [`CallError::Stopped`] when a bound stopped the
    /// call before it produced a value.
    pub async fn call_with<I, T>(
        &mut self,
        method: &Method<T>,
        input: &I,
        bounds: RunOptions,
    ) -> Result<T, CallError>
    where
        I: Serialize + ?Sized,
        T: DeserializeOwned + JsonSchema,
    {
        let rendered = serde_json::to_string_pretty(input).map_err(|e| {
            CallError::Precondition(format!(
                "the input to {:?} is not serializable: {e}",
                method.name()
            ))
        })?;

        let options = TurnOptions {
            role: self.state.role.clone().or_else(|| method.role.clone()),
            no_tools: method.strategy == Strategy::Predict,
            facts: Self::prediction_facts(method),
        };

        let mut message = method.instruction(&rendered);
        let mut attempts = 0;

        // Bounded correction. Each rejected answer stays in the thread and the
        // diagnostic is appended after it, so the model sees what it got wrong
        // rather than being asked again from a clean slate.
        let started = std::time::Instant::now();
        let mut spent: u64 = 0;
        loop {
            let attempt_bounds = RunOptions {
                deadline: bounds.deadline.map(|d| d.saturating_sub(started.elapsed())),
                max_output_tokens: bounds
                    .max_output_tokens
                    .map(|max| max.saturating_sub(spent)),
                ..bounds.clone()
            };
            let outcome = self
                .run(Entry::Message(message.clone()), &options, &attempt_bounds)
                .await?;
            spent += outcome.usage.output_tokens.unwrap_or(0);
            if !matches!(outcome.conclusion, RunConclusion::Success) {
                return Err(CallError::Stopped {
                    conclusion: outcome.conclusion,
                });
            }
            let last = outcome.reply;
            attempts += 1;

            // `structural` separates "could not be read as the type at all"
            // from "read fine, but broke an invariant" - two different reports
            // to the caller, and only the second proves the model understood
            // the shape it was asked for.
            let (structural, detail) = match parse_candidate::<T>(&last) {
                Ok(value) => match method.postcondition.as_ref().map(|c| c(&value)) {
                    None | Some(Ok(())) => return Ok(value),
                    Some(Err(why)) => (false, why),
                },
                Err(why) => (true, why),
            };

            if attempts > method.max_repairs {
                let type_name = std::any::type_name::<T>();
                return Err(if structural {
                    CallError::Invalid {
                        type_name,
                        attempts,
                        detail,
                        last,
                    }
                } else {
                    CallError::Postcondition {
                        type_name,
                        attempts,
                        detail,
                        last,
                    }
                });
            }

            self.state.bound_last_reply();
            message = format!(
                "That answer was rejected: {detail}\n\nReply again with nothing but a JSON \
                 object matching the required schema."
            );
        }
    }

    /// The context facts a `predict` session needs to constrain its turn.
    fn prediction_facts<T>(method: &Method<T>) -> serde_json::Map<String, serde_json::Value>
    where
        T: DeserializeOwned + JsonSchema,
    {
        let mut facts = serde_json::Map::new();
        if method.strategy == Strategy::Predict {
            facts.insert(
                sven_machines::machines::predict::SCHEMA_FACT.to_string(),
                method.schema(),
            );
            facts.insert(
                sven_machines::machines::predict::SCHEMA_NAME_FACT.to_string(),
                serde_json::Value::String(method.name().to_string()),
            );
        }
        facts
    }

    /// Builds a session, posts what starts the run, and folds the result
    /// back in.
    async fn run(
        &mut self,
        entry: Entry,
        options: &TurnOptions,
        bounds: &RunOptions,
    ) -> Result<RunOutcome, CallError> {
        if !self.engine.modes().contains(&self.state.mode) {
            return Err(CallError::Precondition(format!(
                "unknown mode {:?}; this engine can run {:?}",
                self.state.mode,
                self.engine.modes()
            )));
        }

        // A project root is discovered from the way the CLI discovers its
        // project, and confines the built-in tools; without one the session
        // knows no project at all.
        let discovered = project_context(&self.engine, self.engine.paths());
        let runtime_ctx = RuntimeContext {
            system_prompt_override: options.role.clone(),
            no_tools: options.no_tools,
            background_jobs: Some(Arc::clone(&self.jobs)),
            // A run that announces its deadline tells the model its time as
            // the headless runner does (`Time: U of T min used, ...` at the
            // end of each request).
            time_budget: bounds
                .deadline
                .filter(|_| bounds.announce_deadline)
                .map(sven_turn::TimeBudget::starting_now),
            ..discovered
        };

        // The configured tool-round budget reaches the machine through
        // `RuntimeBuilder`, from the engine's config; method facts keep their
        // own keys.
        let facts = options.facts.clone();

        // A message starts a run. An answer or a decision continues the run
        // the agent is parked in, which keeps its id.
        let run_id = match &entry {
            Entry::Message(_) | Entry::Continue | Entry::Goal(_) | Entry::LoopPrompt(_) => {
                RunId::new()
            }
            Entry::Answer { .. } | Entry::Decision { .. } => {
                self.state.open_run.unwrap_or_else(RunId::new)
            }
        };

        // An answer is the result of the call that asked. It goes into the
        // history the session is seeded with, so it is in the thread before
        // the machine resumes and reads it. A decision needs no such thing:
        // an approved call runs and answers itself, a denied one is answered
        // with its reason by the next turn.
        let parked_decision = match &entry {
            Entry::Decision {
                approval_id,
                decision,
            } => Some((*approval_id, decision.clone())),
            _ => None,
        };
        let (event, prompt) = match entry {
            Entry::Message(text) => (
                Event::UserMessage { text: text.clone() },
                Some(Message::user(text)),
            ),
            Entry::Answer {
                question_id,
                call_ref,
                answer,
            } => {
                self.state
                    .push_message(Message::tool_result(call_ref, answer.clone()));
                (
                    Event::HumanAnswered {
                        question_id,
                        answer,
                    },
                    None,
                )
            }
            Entry::Decision {
                approval_id,
                decision,
            } => (
                match decision {
                    Decision::Approve => Event::HumanApproved { approval_id },
                    Decision::Deny { reason } => Event::HumanRejected {
                        approval_id,
                        reason: Some(reason),
                    },
                },
                None,
            ),
            // The caller waits for the run, so the command is its turn.
            Entry::Goal(command) => (
                Event::Goal {
                    command,
                    awaits_answer: true,
                },
                None,
            ),
            // A loop's prompt is a host notice that starts a turn: recorded
            // in the thread as the host's, never as the person's.
            Entry::LoopPrompt(notice) => (
                Event::Notice {
                    notice,
                    start_turn: true,
                },
                None,
            ),
            // A continuation asks the machine to produce the conversation's
            // next turn; it adds no message of its own.
            Entry::Continue => (
                Event::Internal(InternalEvent::Custom {
                    name: sven_machines::CONTINUE_SIGNAL.to_string(),
                    payload: serde_json::Value::Null,
                }),
                None,
            ),
        };

        let human = self.gates.clone().or_else(|| self.engine.human());
        let (builder, abort_slot) = self.engine.session_builder(SessionParts {
            config: self.engine.config(),
            mode: self.state.mode.clone(),
            runtime: runtime_ctx,
            decoding: bounds.decoding,
            extra_tools: self.extra_tools(),
            human: human.clone(),
        });
        let mut builder = builder
            .with_context_facts(facts)
            .with_initial_history(self.state.history.clone());
        if self.engine.parks_approvals() {
            builder = builder.with_parked_approvals();
        }
        if let Some(desk) = &self.desk {
            builder = builder.with_conversation_loop(Arc::new(drive::DeskRunner(Arc::clone(desk))));
        }
        if let Some(snapshot) = self.state.kernel.clone() {
            builder = builder.with_kernel_snapshot(snapshot);
        }
        if let Some(log) = self.engine.audit_log() {
            builder = builder.with_audit_log_path(log.to_path_buf());
        }

        let bundle = builder.build_session().await?;
        if let Some((approval_id, decision)) = &parked_decision {
            self.record_parked_decision(&bundle.handle, *approval_id, decision);
        }
        self.state.model = Some(match self.engine.provider() {
            Some(provider) => provider.model_name().to_string(),
            None => self.engine.config().model.name.clone(),
        });
        answer_gates(bundle.channels, run_id, human);

        let mut observations = bundle.handle.subscribe_observations();
        let mut tool_calls = 0_u64;
        // The history as seeded, so the store can be checked for this turn's
        // messages once it ends (see `take_history`).
        let seeded = self.state.history.len();
        self.state.ensure_record();
        // What the directory held before the agent first acted in it.
        if self.state.record.is_empty() && self.state.workspace_revision.is_none() {
            self.state.workspace_revision = self
                .engine
                .working_directory()
                .and_then(|dir| sven_workspace::workspace_revision(&dir));
        }
        let record_base = self.state.record.len();
        if let Some(message) = prompt {
            self.state.push_message(message);
        }
        // Compactions this run's events announced, and where in the record.
        let thread = sven_machines::mode::primary_thread(&self.state.mode).to_string();
        let mut run_marks = crate::state::RunMarks::default();

        if !bundle.handle.sink().emit(event).await {
            return Err(CallError::Infrastructure(anyhow::anyhow!(
                "kernel event queue closed before the message was delivered"
            )));
        }

        // A step ends when the kernel has nothing left to do. For a machine
        // that drives the model that is the end of its turn; for one that does
        // not - a custom machine answering from its own state, say - no turn
        // ever completes, and waiting for one would hang forever. Racing the
        // two means neither kind has to know about the other.
        //
        // `capture` is served only once the event queue has drained, so it is
        // exactly the "nothing left to do" signal. The select prefers
        // observations so that a model turn still ends on `TurnComplete`, with
        // its text collected, rather than on quiescence a moment later.
        let mut reply = String::new();
        // What the run ended on: the text since the last tool call.
        let mut closing_text = String::new();
        let settled = bundle.runtime.capture();
        tokio::pin!(settled);
        let mut snapshot = None;
        // The FIRST hard failure of the turn, if any. `SessionEvent::Error` is
        // reserved for exactly that - a turn that merely produced nothing is
        // an ordinary empty turn and never reports one - so seeing it means
        // the turn did not do what it was asked. Keeping the first rather than
        // the last keeps the cause instead of whatever it cascaded into.
        //
        // This has to be tracked separately from `reply` because the executor
        // emits `Error` and then `TurnComplete`: without it, a turn that
        // failed is indistinguishable here from a turn that answered with an
        // empty string, and `send` returns `Ok("")` for both.
        let mut failure: Option<String> = None;
        let started = std::time::Instant::now();
        let mut meter = Meter::default();
        // Set by the first bound that fires; the run then winds down and
        // reports it rather than `Success`.
        let mut stopped: Option<RunConclusion> = None;
        // What the stop said ended the run, for the calls it left unanswered.
        let mut stop_reason: Option<String> = None;
        let cancel = bounds.cancel.clone().unwrap_or_default();
        let deadline = tokio::time::sleep(bounds.deadline.unwrap_or(Duration::MAX / 4));
        tokio::pin!(deadline);
        // How long a stopped run may take to wind down before it is left.
        let mut wind_down = std::pin::pin!(tokio::time::sleep(Duration::MAX / 4));

        loop {
            tokio::select! {
                biased;
                () = cancel.cancelled(), if stopped.is_none() => {
                    stopped = Some(RunConclusion::Cancelled);
                    let why = cancel
                        .reason()
                        .unwrap_or_else(|| "run cancelled by the caller".to_string());
                    stop(&bundle.handle, &abort_slot, wind_down.as_mut(), &why).await;
                    stop_reason = Some(why);
                }
                () = &mut deadline, if stopped.is_none() && bounds.deadline.is_some() => {
                    stopped = Some(RunConclusion::Timeout);
                    stop(
                        &bundle.handle,
                        &abort_slot,
                        wind_down.as_mut(),
                        DEADLINE_REACHED,
                    )
                    .await;
                    stop_reason = Some(DEADLINE_REACHED.to_string());
                }
                () = &mut wind_down, if stopped.is_some() => break,
                event = observations.recv() => match event {
                    Ok(event) => {
                        let done = matches!(
                            event,
                            SessionEvent::TurnComplete | SessionEvent::Aborted { .. }
                        );
                        meter.observe(&event, Some(self.state.record.len()));
                        match &event {
                            // Checked on the record that closes a request, the
                            // last event of its response: the reply that spends
                            // the budget is filed first, and is a step of the
                            // trajectory like any other. Stopping on the usage
                            // frame a server sends before its stream ends
                            // aborted the turn before its reply was filed.
                            SessionEvent::TokenUsage {
                                breakdown: Some(_), ..
                            } => {
                                let spent = meter.output_tokens();
                                if stopped.is_none()
                                    && bounds.max_output_tokens.is_some_and(|max| spent >= max)
                                {
                                    stopped = Some(RunConclusion::BudgetExhausted);
                                    stop(
                                        &bundle.handle,
                                        &abort_slot,
                                        wind_down.as_mut(),
                                        BUDGET_REACHED,
                                    )
                                    .await;
                                    stop_reason = Some(BUDGET_REACHED.to_string());
                                }
                            }
                            SessionEvent::TextComplete(text) => {
                                reply.push_str(text);
                                closing_text.clone_from(text);
                            }
                            SessionEvent::ToolCallStarted(_) => {
                                closing_text.clear();
                                tool_calls += 1;
                            }
                            SessionEvent::Aborted { partial_text } => reply.push_str(partial_text),
                            SessionEvent::Error(message) => {
                                failure.get_or_insert_with(|| message.clone());
                            }
                            _ => {}
                        }
                        if let SessionEvent::ContextCompacted {
                            tokens_before,
                            tokens_after,
                            strategy,
                            turn,
                            ..
                        } = &event
                        {
                            run_marks.compactions.push(crate::state::CompactionMark {
                                at: self.state.record.len(),
                                compaction: sven_vocab::CompactionRecord {
                                    thread: thread.clone(),
                                    tokens_before: *tokens_before,
                                    tokens_after: *tokens_after,
                                    strategy: strategy.clone(),
                                    turn: *turn,
                                },
                            });
                        }
                        if let SessionEvent::ContextRewritten {
                            segment,
                            cause,
                            replaced,
                        } = &event
                        {
                            run_marks.rewrites.push(crate::state::RewriteMark {
                                at: self.state.record.len(),
                                segment: *segment,
                                cause: *cause,
                                replaced: replaced.as_deref().cloned(),
                            });
                        }
                        reduce_history(&event, &mut self.state.history);
                        reduce_history(&event, &mut self.state.record);
                        if matches!(
                            event,
                            SessionEvent::ToolCallFinished { .. } | SessionEvent::TurnComplete
                        ) {
                            if let Some(why) =
                                self.flush_journal(meter.closed(), &run_marks, false)
                            {
                                self.publish(
                                    run_id,
                                    SessionEvent::Warning(format!(
                                        "trajectory journal stopped: {why}"
                                    )),
                                );
                            }
                        }
                        self.publish(run_id, event);
                        if done {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    // The kernel's observations outran this loop: say so in the
                    // stream instead of letting the gap pass unseen.
                    Err(broadcast::error::RecvError::Lagged(count)) => {
                        self.publish(run_id, SessionEvent::EventsDropped { count });
                    }
                },
                captured = &mut settled => {
                    snapshot = captured;
                    break;
                }
            }
        }

        // Capture where the kernel ended up before the session is torn down, so
        // the next step resumes here instead of re-entering from the top. When
        // the loop ended on a completed turn the in-flight request was dropped,
        // so ask again.
        self.state.kernel = match snapshot {
            Some(snapshot) => Some(snapshot),
            None => bundle.runtime.capture().await,
        };
        let placeable_until = self.take_history(&bundle.handle, seeded, record_base, run_marks);
        let (usage, requests) = meter.finish(started.elapsed());
        self.state.absorb_requests(requests, placeable_until);
        self.take_offered_tools(&bundle.handle, options.no_tools);
        // A run parked on a question or an approval continues its last step in
        // the next run, so that step is not settled yet.
        let parked = self.state.kernel.as_ref().is_some_and(|snapshot| {
            snapshot.context.pending_question.is_some()
                || snapshot.context.pending_approval.is_some()
        });
        // A stopped run can leave calls the model made without a result. They
        // are answered here, where they were made, rather than by the next
        // run's first turn after its message: the record then reads in the
        // order things happened and the next run's thread starts valid.
        if let (Some(why), false) = (&stop_reason, parked) {
            self.state.answer_open_calls(why);
        }
        if let Some(why) = self.flush_journal(&[], &crate::state::RunMarks::default(), !parked) {
            self.publish(
                run_id,
                SessionEvent::Warning(format!("trajectory journal stopped: {why}")),
            );
        }

        // Report the failure only after the kernel state above is stored, so a
        // caller that retries or inspects the agent resumes from where the
        // turn actually stopped rather than from before it started. The text
        // collected before the failure is folded into the error rather than
        // returned: a partial answer from a turn that failed is not an answer,
        // and every other surface (ACP, the CI runner) already treats a
        // `SessionEvent::Error` as fatal to the turn.
        if stopped.is_none() {
            if let Some(message) = failure {
                let refused = bundle
                    .handle
                    .read_conversation(|store| store.sampling_refusal().cloned());
                return Err(match refused {
                    Some(refused) => CallError::SamplingRefused(refused),
                    None => CallError::Infrastructure(anyhow::anyhow!(message)),
                });
            }
        }
        let rounds_ran_out = self.state.kernel.as_ref().is_some_and(|snapshot| {
            snapshot.context.fact(MAX_ROUNDS_REACHED_FACT) == Some(&serde_json::json!(true))
        });
        let question = self
            .state
            .kernel
            .as_ref()
            .and_then(|snapshot| snapshot.context.pending_question.as_ref())
            .map(Question::from_pending);
        // An approval left pending by a run that did not park it (cancelled
        // while it waited on a handler) is not one to decide later.
        let approval = self
            .state
            .kernel
            .as_ref()
            .filter(|_| self.engine.parks_approvals())
            .and_then(|snapshot| {
                let pending = snapshot.context.pending_approval.as_ref()?;
                Some(Approval::from_pending(pending, run_id, &snapshot.context))
            });
        let conclusion = stopped.unwrap_or(if question.is_some() || approval.is_some() {
            RunConclusion::Waiting
        } else if rounds_ran_out {
            RunConclusion::BudgetExhausted
        } else if sven_session_model::announces_unfinished_work(&closing_text) {
            RunConclusion::StoppedWithoutConclusion
        } else {
            RunConclusion::Success
        });
        let waiting = conclusion == RunConclusion::Waiting;
        self.state.open_run = waiting.then_some(run_id);
        Ok(RunOutcome {
            conclusion,
            reply,
            usage,
            question: question.filter(|_| waiting),
            approval: approval.filter(|_| waiting),
            tool_calls,
        })
    }

    /// Numbers `event` and delivers it to the subscribers. Delivery never
    /// waits for a subscriber: one that is too far behind is told it missed
    /// events (see [`EventStream`]).
    fn publish(&mut self, run_id: RunId, event: SessionEvent) {
        let seq = self.state.next_event_seq;
        self.state.next_event_seq += 1;
        let _ = self.events.send(RunEvent { seq, run_id, event });
    }
}
