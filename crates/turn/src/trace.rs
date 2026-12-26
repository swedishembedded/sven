// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for finding where the time of an
// agent run goes, across the agents and model servers it calls, for its
// clients. If your team needs expertise in latency tracing of AI agent
// systems then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The trace of one session's turns: which trace a turn runs under, and one
//! record per stage of it.
//!
//! A [`TurnTrace`] belongs to one session and is handed to what the session
//! builds (its turn executor, its sub-agent tool) and to the surface that
//! drives it; nothing is global. A surface opens the turn with
//! [`TurnTrace::open_turn`], passing the context the caller sent, if any; the
//! stages inside it ([`TurnTrace::open`]) get child spans, and the context of
//! a stage is what goes on the wire of the call it makes. With no turn open,
//! stages are inert: no context, no record, the call as it always was.
//!
//! Each finished stage is one [`StageRecord`] in the session's bounded log
//! (readable with [`TurnTrace::records`]) and one `tracing` event on the
//! `sven::trace` target with the same bounded fields. A record holds ids,
//! a stage name from a fixed set, times and an outcome: never a prompt, a
//! path or any other content.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sven_rt::{Instant, SystemTime, UNIX_EPOCH};
use sven_vocab::TraceContext;

/// Most records a session keeps; the oldest is dropped (and counted) beyond.
pub const MAX_STAGE_RECORDS: usize = 256;

/// What a stage of a turn is: a fixed set, so records stay bounded in kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// A whole turn: from the prompt arriving to its answer.
    Turn,
    /// One request to the model server, streamed to its end.
    ModelRequest,
    /// One sub-agent run by the `task` tool.
    SubAgent,
    /// Preparing where a session works: its directory, scratch space and
    /// the runtime context its tools and prompt are built from. Once per
    /// session, inside its first turn.
    WorkspacePrepare,
    /// Asking the model server what it serves, so the first request is
    /// sized to the real window. Once per session.
    ModelProbe,
    /// Starting the connections to the configured MCP servers. Once per
    /// session.
    McpConnect,
    /// Waiting for every MCP server to answer, so the first answer already
    /// has its tools; bounded by the session's wait. Once per session.
    McpWait,
    /// Reading the skills the session offers, the signed-in server's
    /// included. Once per session.
    SkillsLoad,
    /// Opening the memory store the session reads and writes. Once per
    /// session.
    MemoryOpen,
    /// Building the tool registry from the built-in, MCP and extra tools.
    /// Once per session.
    ToolRegistry,
    /// Wiring the session's project knowledge (the chunk index its tools
    /// search). Once per session.
    ContextBuild,
    /// Composing the system prompt and seeding the conversation with it and
    /// the history kept so far. Once per session.
    SystemPrompt,
    /// Assembling the executors and starting the kernel that runs the
    /// session. Once per session.
    KernelStart,
    /// Building one model request: the messages, the tools offered and the
    /// compaction decision, up to the request itself. Every turn.
    PromptBuild,
    /// Finishing a turn once its last token is in: the final events are
    /// uploaded and the conversation is kept. Every turn.
    TurnClose,
}

impl Stage {
    /// The name the record carries.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::ModelRequest => "model_request",
            Self::SubAgent => "sub_agent",
            Self::WorkspacePrepare => "workspace_prepare",
            Self::ModelProbe => "model_probe",
            Self::McpConnect => "mcp_connect",
            Self::McpWait => "mcp_wait",
            Self::SkillsLoad => "skills_load",
            Self::MemoryOpen => "memory_open",
            Self::ToolRegistry => "tool_registry",
            Self::ContextBuild => "context_build",
            Self::SystemPrompt => "system_prompt",
            Self::KernelStart => "kernel_start",
            Self::PromptBuild => "prompt_build",
            Self::TurnClose => "turn_close",
        }
    }
}

/// How a stage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    Error,
    /// Stopped by the person or a deadline, or abandoned before it finished.
    Cancelled,
}

impl Outcome {
    /// How a stage that returned `result` ended: an abort (the person's, a
    /// deadline's or a watchdog's) is a cancellation, any other error an error.
    #[must_use]
    pub fn of<T>(result: &anyhow::Result<T>) -> Self {
        match result {
            Ok(_) => Self::Ok,
            Err(e) if e.downcast_ref::<crate::AbortedError>().is_some() => Self::Cancelled,
            Err(_) => Self::Error,
        }
    }

    /// The name the record carries.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

/// One finished stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageRecord {
    pub trace_id: String,
    pub span_id: String,
    /// The span this one is a child of; `None` for a trace's first span.
    pub parent_span_id: Option<String>,
    pub stage: Stage,
    /// Milliseconds since the Unix epoch when the stage began.
    pub start_unix_ms: u64,
    pub duration: Duration,
    pub outcome: Outcome,
}

#[derive(Default)]
struct Inner {
    turn: Mutex<Option<TraceContext>>,
    log: Mutex<Log>,
}

#[derive(Default)]
struct Log {
    records: VecDeque<StageRecord>,
    dropped: u64,
}

/// The trace of one session; cheap to clone, every clone is the same trace.
#[derive(Clone, Default)]
pub struct TurnTrace {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TurnTrace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TurnTrace")
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TurnTrace {
    /// Opens the turn a prompt starts: under `parent` when the caller sent a
    /// context (the turn is a child span of it), as a new trace otherwise.
    /// Ends when the returned span is finished or dropped.
    pub fn open_turn(&self, parent: Option<&TraceContext>) -> StageSpan {
        let context = parent.map_or_else(TraceContext::root, TraceContext::child);
        *lock(&self.inner.turn) = Some(context.clone());
        StageSpan::start(
            self.clone(),
            Stage::Turn,
            context,
            parent.map(TraceContext::span_id),
        )
    }

    /// Opens a stage of the turn in flight, a child span of it. With no turn
    /// open the span is inert.
    pub fn open(&self, stage: Stage) -> StageSpan {
        let Some(turn) = lock(&self.inner.turn).clone() else {
            return StageSpan::inert();
        };
        StageSpan::start(self.clone(), stage, turn.child(), Some(turn.span_id()))
    }

    /// The finished stages, oldest first (at most [`MAX_STAGE_RECORDS`]).
    #[must_use]
    pub fn records(&self) -> Vec<StageRecord> {
        lock(&self.inner.log).records.iter().cloned().collect()
    }

    /// How many records were dropped to stay within [`MAX_STAGE_RECORDS`].
    #[must_use]
    pub fn dropped(&self) -> u64 {
        lock(&self.inner.log).dropped
    }

    fn record(&self, record: StageRecord) {
        tracing::info!(
            target: "sven::trace",
            trace_id = %record.trace_id,
            span_id = %record.span_id,
            parent_span_id = record.parent_span_id.as_deref().unwrap_or(""),
            stage = record.stage.name(),
            start_unix_ms = record.start_unix_ms,
            duration_ms = u64::try_from(record.duration.as_millis()).unwrap_or(u64::MAX),
            outcome = record.outcome.name(),
            "stage"
        );
        let mut log = lock(&self.inner.log);
        if log.records.len() == MAX_STAGE_RECORDS {
            log.records.pop_front();
            log.dropped += 1;
        }
        log.records.push_back(record);
    }
}

/// A stage in progress. Finishing it records it; dropping it unfinished
/// records it as cancelled, so an abandoned stage is never lost.
#[must_use = "a stage is recorded when it is finished or dropped"]
pub struct StageSpan {
    live: Option<Live>,
}

struct Live {
    trace: TurnTrace,
    stage: Stage,
    context: TraceContext,
    parent_span_id: Option<String>,
    started: Instant,
    start_unix_ms: u64,
}

impl StageSpan {
    fn inert() -> Self {
        Self { live: None }
    }

    fn start(
        trace: TurnTrace,
        stage: Stage,
        context: TraceContext,
        parent_span_id: Option<String>,
    ) -> Self {
        let start_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
        Self {
            live: Some(Live {
                trace,
                stage,
                context,
                parent_span_id,
                started: Instant::now(),
                start_unix_ms,
            }),
        }
    }

    /// The context of the call this stage makes: what goes on its wire.
    #[must_use]
    pub fn context(&self) -> Option<&TraceContext> {
        self.live.as_ref().map(|live| &live.context)
    }

    /// Ends the stage with `outcome`.
    pub fn finish(mut self, outcome: Outcome) {
        self.end(outcome);
    }

    fn end(&mut self, outcome: Outcome) {
        let Some(live) = self.live.take() else {
            return;
        };
        if live.stage == Stage::Turn {
            // Only its own turn: a turn opened since is still the current one.
            let mut current = lock(&live.trace.inner.turn);
            if current
                .as_ref()
                .is_some_and(|c| c.span_id() == live.context.span_id())
            {
                *current = None;
            }
        }
        live.trace.record(StageRecord {
            trace_id: live.context.trace_id(),
            span_id: live.context.span_id(),
            parent_span_id: live.parent_span_id,
            stage: live.stage,
            start_unix_ms: live.start_unix_ms,
            duration: live.started.elapsed(),
            outcome,
        });
    }
}

impl Drop for StageSpan {
    fn drop(&mut self) {
        self.end(Outcome::Cancelled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALLER: &str = "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01";

    #[test]
    fn a_turn_under_a_callers_context_joins_its_trace_and_stages_are_its_children() {
        let trace = TurnTrace::default();
        let caller = TraceContext::parse(CALLER, None).unwrap();
        let turn = trace.open_turn(Some(&caller));
        let turn_span = turn.context().unwrap().span_id();
        let request = trace.open(Stage::ModelRequest);
        let sent = request.context().unwrap().clone();
        request.finish(Outcome::Ok);
        turn.finish(Outcome::Ok);

        let records = trace.records();
        assert_eq!(records.len(), 2);
        let (request, turn) = (&records[0], &records[1]);
        assert_eq!(turn.stage, Stage::Turn);
        assert_eq!(turn.trace_id, caller.trace_id());
        assert_eq!(
            turn.parent_span_id.as_deref(),
            Some(caller.span_id().as_str())
        );
        assert_eq!(request.stage, Stage::ModelRequest);
        assert_eq!(request.trace_id, caller.trace_id());
        assert_eq!(request.parent_span_id.as_deref(), Some(turn_span.as_str()));
        assert_eq!(
            request.span_id,
            sent.span_id(),
            "the wire carries the stage's own span"
        );
    }

    #[test]
    fn a_turn_without_a_callers_context_starts_a_new_trace() {
        let trace = TurnTrace::default();
        trace.open_turn(None).finish(Outcome::Ok);
        let record = &trace.records()[0];
        assert_eq!(record.parent_span_id, None);
        assert_eq!(record.trace_id.len(), 32);
    }

    #[test]
    fn with_no_turn_open_a_stage_is_inert() {
        let trace = TurnTrace::default();
        let stage = trace.open(Stage::ModelRequest);
        assert!(stage.context().is_none());
        stage.finish(Outcome::Ok);
        assert!(trace.records().is_empty());
        trace.open_turn(None).finish(Outcome::Ok);
        assert!(
            trace.open(Stage::ModelRequest).context().is_none(),
            "the turn ended"
        );
    }

    #[test]
    fn a_turn_that_ends_after_the_next_one_opened_leaves_the_next_current() {
        let trace = TurnTrace::default();
        let first = trace.open_turn(None);
        let second = trace.open_turn(None);
        let current = second.context().unwrap().span_id();
        first.finish(Outcome::Ok);
        let stage = trace.open(Stage::ModelRequest);
        let parent = trace.records()[0].span_id.clone();
        assert_ne!(parent, current);
        assert_eq!(
            stage.context().unwrap().trace_id(),
            second.context().unwrap().trace_id()
        );
        stage.finish(Outcome::Ok);
        second.finish(Outcome::Ok);
        let records = trace.records();
        assert_eq!(records[1].parent_span_id.as_deref(), Some(current.as_str()));
    }

    #[test]
    fn an_abandoned_stage_is_recorded_as_cancelled() {
        let trace = TurnTrace::default();
        drop(trace.open_turn(None));
        assert_eq!(trace.records()[0].outcome, Outcome::Cancelled);
    }

    #[test]
    fn the_log_is_bounded_and_counts_what_it_drops() {
        let trace = TurnTrace::default();
        for _ in 0..MAX_STAGE_RECORDS + 3 {
            trace.open_turn(None).finish(Outcome::Error);
        }
        assert_eq!(trace.records().len(), MAX_STAGE_RECORDS);
        assert_eq!(trace.dropped(), 3);
    }
}
