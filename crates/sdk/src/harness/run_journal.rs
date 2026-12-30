// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! A harness run's journal, written as the run goes.
//!
//! The run's progress (each step started, attempt ended, gate verdict, what
//! it published) is its trace, and the trace is journaled on the kernel's
//! dispatch barrier: the transition that recorded a step holds its effects
//! until the step's entries are on disk. So the work after a step never
//! starts before its record is kept, a checkpoint handed to the host on the
//! same barrier never covers an entry the journal lacks, and a run killed at
//! any moment keeps every entry its last checkpoint covers. Trace records are
//! journaled by their index in the trace, once: a resumed run starts after
//! the records its checkpoint carried, so continuing the journal writes none
//! of them again.
//!
//! The run's start is written before the run is kicked. The kernel session's
//! own events (messages, tool calls and results) and the run's other events
//! go through one writer task, appended as they arrive; every one is written
//! by the time `execute` returns. The journal reads the kernel session's
//! events itself, in the order the kernel published them, and files them on
//! the thread of the step execution that took them before the trace moves on
//! to the next one: the host's own view of the events may lag behind the
//! kernel, and an event it relays late must not land on the next step's
//! thread (SL-SPEC-014 NST-1).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use sha2::Digest as _;
use sven_bootstrap::DispatchBarrier;
use sven_harness_runtime::{harness_event, TraceRecord, RUN_STATE_FACT};
use sven_hsm::Context;
use sven_journal::{Body, Folded, Journal, ThreadWhat};
use sven_vocab::SessionEvent;
use tokio::sync::{broadcast, mpsc};

use super::run::{HarnessOutcome, HarnessRun};
use super::run_artifacts::ArtifactNotes;
use super::run_repositories::Repositories;
use crate::error::CallError;
use crate::run::RunOptions;

/// The run's event stream: its live observers, and its journal while the run
/// executes with one.
pub(crate) struct RunEvents {
    live: broadcast::Sender<SessionEvent>,
    journal: Option<RunJournal>,
    /// The host writes the run's end itself (`run_records.rs`): the trace's
    /// `run_ended` is held back, not journaled.
    hold_end: bool,
    held_end: Option<Body>,
}

/// Where an executing run's events are journaled.
///
/// The writer task owns only the [`TraceJournal`] it writes with; the run
/// owns the [`Turns`] that feed it (here and in its dispatch barrier). So the
/// writer ends, and lets go of the journal, once the run is gone, whether
/// `execute` returned or was dropped.
struct RunJournal {
    trace: Arc<TraceJournal>,
    turns: Arc<Mutex<Turns>>,
}

impl RunJournal {
    fn turns(&self) -> std::sync::MutexGuard<'_, Turns> {
        lock_turns(&self.turns)
    }
}

fn lock_turns(turns: &Mutex<Turns>) -> std::sync::MutexGuard<'_, Turns> {
    turns.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An event waiting for the journal, with the step execution that published
/// it: the thread it is filed on is decided when it is published, not when
/// the writer reaches it, so a late event of step N never lands on step N+1's
/// thread or on the main one.
type Queued = (SessionEvent, Option<TurnAt>);

/// Which step execution takes turns now, and the events waiting to be filed
/// under it. One lock holds both, so no event the kernel published before a
/// step started is filed after the step changed.
#[derive(Default)]
struct Turns {
    /// The step execution whose separate agent is taking turns now.
    at: Option<TurnAt>,
    /// The kernel session's events, in the order the kernel published them
    /// ([`RunEvents::observe`]).
    observed: Option<broadcast::Receiver<SessionEvent>>,
    /// To the writer task. Unbounded so a slow disk never holds the run up or
    /// drops an entry; only events the journal keeps are queued (no deltas,
    /// no progress), so it grows with what the journal will hold anyway.
    /// `None` once the run executed: the writer then ends.
    queue: Option<mpsc::UnboundedSender<Queued>>,
}

impl Turns {
    /// Queues every event the kernel published that is not queued yet, under
    /// the step execution that takes turns now. A stretch the journal fell
    /// too far behind to read is queued as the count of events it lost.
    fn drain(&mut self) {
        let Self {
            at,
            observed,
            queue,
        } = self;
        let Some(observed) = observed else {
            return;
        };
        loop {
            let event = match observed.try_recv() {
                Ok(event) => event,
                Err(broadcast::error::TryRecvError::Lagged(count)) => {
                    SessionEvent::EventsDropped { count }
                }
                Err(_) => return,
            };
            if Journal::journals(&event) {
                if let Some(queue) = queue {
                    let _ = queue.send((event, at.clone()));
                }
            }
        }
    }

    /// Queues what the kernel published that is not queued yet and closes
    /// the queue: the writer ends once it has written what is queued.
    fn close(&mut self) {
        self.drain();
        self.observed = None;
        self.queue = None;
    }

    /// Queues `event` after what the kernel published before it.
    fn queue(&mut self, event: SessionEvent) {
        self.drain();
        if let Some(queue) = &self.queue {
            let _ = queue.send((event, self.at.clone()));
        }
    }
}

impl Default for RunEvents {
    fn default() -> Self {
        Self {
            live: broadcast::channel(256).0,
            journal: None,
            hold_end: false,
            held_end: None,
        }
    }
}

impl RunEvents {
    /// Holds the trace's `run_ended` back from the journal.
    pub(crate) fn hold_end(&mut self) {
        self.hold_end = true;
    }

    /// The `run_ended` held back, once the run executed.
    pub(crate) fn take_held_end(&mut self) -> Option<Body> {
        self.held_end.take()
    }

    /// A receiver of the live stream.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.live.subscribe()
    }

    /// Publishes `event`, one the run makes itself: queued for the journal
    /// (when the run has one and the journal keeps it), then to whoever
    /// observes.
    pub(crate) fn send(&self, event: SessionEvent) {
        if let Some(journal) = &self.journal {
            if Journal::journals(&event) {
                journal.turns().queue(event.clone());
            }
        }
        let _ = self.live.send(event);
    }

    /// Has the journal read the kernel session's events from `observed`,
    /// subscribed before the run is kicked. Without a journal, nothing.
    pub(crate) fn observe(&self, observed: broadcast::Receiver<SessionEvent>) {
        if let Some(journal) = &self.journal {
            journal.turns().observed = Some(observed);
        }
    }

    /// Publishes an event of the kernel session to whoever observes. The
    /// journal reads those itself ([`Self::observe`]): this only has it
    /// catch up, so entries are appended as the run goes.
    pub(crate) fn relay(&self, event: SessionEvent) {
        if let Some(journal) = &self.journal {
            journal.turns().drain();
        }
        let _ = self.live.send(event);
    }

    /// Publishes a trace record's event to the observers only: the trace is
    /// journaled on the dispatch barrier ([`Self::trace_barrier`]).
    pub(crate) fn send_live(&self, event: SessionEvent) {
        let _ = self.live.send(event);
    }

    /// Publishes `event` once it is on disk: the run's start, which every
    /// entry of the run follows.
    pub(crate) async fn announce(&self, event: SessionEvent) {
        if let Some(journal) = &self.journal {
            let trace = Arc::clone(&journal.trace);
            let observed = event.clone();
            blocking(move || trace.journal.record_event(&observed).map(drop)).await;
        }
        let _ = self.live.send(event);
    }

    /// The barrier that journals each transition's new trace records before
    /// its effects run, the first `seen` (a resumed run's) excepted; `None`
    /// without a journal. Each step execution names the git repositories of
    /// `workspace` it used (`run_repositories.rs`).
    pub(crate) fn trace_barrier(
        &self,
        seen: usize,
        workspace: Option<std::path::PathBuf>,
        artifacts: ArtifactNotes,
    ) -> Option<DispatchBarrier> {
        let journal = self.journal.as_ref()?;
        let (trace, turns) = (Arc::clone(&journal.trace), Arc::clone(&journal.turns));
        {
            let mut cursor = trace.lock();
            cursor.artifacts = artifacts;
            cursor.recorded = seen;
            cursor.repositories = Repositories::in_workspace(workspace);
        }
        Some(Arc::new(move |_state: &str, ctx: &Context| {
            let records = trace.unrecorded(ctx)?;
            let (trace, turns) = (Arc::clone(&trace), Arc::clone(&turns));
            Some(Box::pin(async move {
                blocking(move || {
                    trace.append(records, &turns);
                    Ok(())
                })
                .await;
            }))
        }))
    }

    /// Journals what the run's final context holds of its trace that no
    /// barrier did.
    pub(crate) async fn journal_trace(&self, ctx: &Context) {
        let Some(journal) = &self.journal else {
            return;
        };
        let Some(records) = journal.trace.unrecorded(ctx) else {
            return;
        };
        let (trace, turns) = (Arc::clone(&journal.trace), Arc::clone(&journal.turns));
        blocking(move || {
            trace.append(records, &turns);
            Ok(())
        })
        .await;
    }
}

/// The trace side of a run's journal: how far the trace is journaled.
struct TraceJournal {
    journal: Journal,
    run_id: String,
    /// The run's end is held back for its host to write.
    hold_end: bool,
    cursor: Mutex<Cursor>,
}

#[derive(Default)]
struct Cursor {
    /// The trace records journaled (or carried by the checkpoint resumed).
    recorded: usize,
    /// When the previous record was journaled: a step's duration is the gap.
    observed: Option<std::time::Instant>,
    /// The workspace's repositories, between a step's start and its end.
    repositories: Repositories,
    /// The artifact versions the run's steps used.
    artifacts: ArtifactNotes,
    /// The run's end, held back.
    held_end: Option<Body>,
    /// The step whose separate agent is taking turns, until another step
    /// starts.
    turn: Option<TurnAt>,
    /// The item of a for-each whose body runs, and the attempt at it.
    item: Option<(String, u64)>,
    /// The nested threads of this journal that are opened: read from it when
    /// the first turn is written, so a resumed run opens none twice.
    opened: Option<HashSet<String>>,
}

/// The step execution that the turns on the run's event stream belong to
/// (SL-SPEC-014 NST-1).
#[derive(Debug, Clone)]
struct TurnAt {
    step: String,
    item: Option<String>,
    attempt: Option<u64>,
}

/// The primitives whose turns a separate agent takes: they are on a thread
/// of their own. A gate's command or an assignment takes none.
const TURN_PRIMITIVES: [&str; 3] = ["agent", "predict", "delegate"];

/// Events of the run itself, not of an agent's turns: they stay on the
/// thread the run's journal writes to.
fn is_run_event(event: &SessionEvent) -> bool {
    matches!(
        event,
        SessionEvent::Harness { .. } | SessionEvent::EventsDropped { .. }
    )
}

/// The name of the thread of one step execution: made from the run, the
/// step and the item, and plain enough to be a directory (NST-1). Each part is
/// escaped (a character that is not a letter or a digit becomes `_` and its
/// byte in hex), so the `-` between parts occurs in no part and two step
/// executions never share a name: `a-b` with item `c` differs from `a` with
/// item `b-c`. A name that would be too long keeps the start of it and the
/// digest of all of it.
fn step_thread(run: &str, at: &TurnAt) -> String {
    let plain = |text: &str| -> String {
        text.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() {
                    char::from(b).to_string()
                } else {
                    format!("_{b:02x}")
                }
            })
            .collect()
    };
    let mut parts = vec!["step".to_string(), plain(run), plain(&at.step)];
    parts.extend(at.item.as_deref().map(plain));
    let name = parts.join("-");
    if name.len() <= STEP_THREAD_MAX {
        return name;
    }
    let digest = sha2::Sha256::digest(format!("{run}\n{}\n{:?}", at.step, at.item));
    let tail: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{}-{tail}", &name[..STEP_THREAD_MAX - tail.len() - 1])
}

/// The longest thread name a step makes (the journal's id rule allows 128;
/// readers of the entry allow fewer).
const STEP_THREAD_MAX: usize = 96;

/// The longest title a thread is opened with.
const MAX_TITLE: usize = 120;

impl Cursor {
    /// Takes note of what `record` says of where the run's turns are taken.
    fn follow(&mut self, record: &TraceRecord) {
        match record {
            TraceRecord::StepStarted { step, primitive } => {
                self.turn = TURN_PRIMITIVES
                    .contains(&primitive.as_str())
                    .then(|| TurnAt {
                        step: step.clone(),
                        item: self.item.as_ref().map(|(item, _)| item.clone()),
                        attempt: self.item.as_ref().map(|(_, attempt)| *attempt),
                    });
            }
            TraceRecord::ItemStarted { item, attempt, .. } => {
                self.item = Some((item.clone(), *attempt));
                self.turn = None;
            }
            TraceRecord::ItemCompleted { .. } | TraceRecord::ItemFailed { .. } => {
                self.item = None;
            }
            _ => {}
        }
    }
}

impl TraceJournal {
    fn lock(&self) -> std::sync::MutexGuard<'_, Cursor> {
        self.cursor.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The records of `ctx`'s trace not journaled yet, with their indices;
    /// `None` when there are none. Cheap when there are none: it runs on
    /// every dispatch.
    fn unrecorded(&self, ctx: &Context) -> Option<Vec<(usize, TraceRecord)>> {
        let trace = ctx.fact(RUN_STATE_FACT)?.get("trace")?.as_array()?;
        let from = self.lock().recorded;
        let new: Vec<(usize, TraceRecord)> = trace
            .get(from..)?
            .iter()
            .enumerate()
            .filter_map(|(offset, record)| {
                serde_json::from_value::<TraceRecord>(Value::clone(record))
                    .ok()
                    .map(|record| (from + offset, record))
            })
            .collect();
        (!new.is_empty()).then_some(new)
    }

    /// Writes an event of the run's kernel session. The turns of a step's
    /// separate agent go to the thread of the step execution `at` that
    /// published them, which a `thread_opened` entry opens at its first
    /// (NST-1, NST-2); what is not a turn stays on the thread the run's
    /// journal writes to.
    fn record_turn(&self, event: &SessionEvent, at: Option<TurnAt>) -> std::io::Result<()> {
        let at = at.filter(|_| !is_run_event(event));
        let Some(at) = at else {
            return self.journal.record_event(event).map(drop);
        };
        let thread = step_thread(&self.run_id, &at);
        let parent = self.journal.thread();
        // The bare end of a turn that wrote nothing here (the conversation
        // took it, and a stop ended it) opens no thread.
        if matches!(event, SessionEvent::TurnComplete)
            && !self.opened(&mut self.lock())?.contains(&thread)
        {
            return Ok(());
        }
        let opening = self.opens(&thread, &parent, &at)?;
        self.journal
            .record_event_in(&thread, event, |folded| {
                if let Some(opened) = opening {
                    folded.insert(
                        0,
                        Folded {
                            thread: thread.clone(),
                            body: opened,
                        },
                    );
                }
            })
            .map(drop)
    }

    /// The nested threads opened so far.
    ///
    /// # Errors
    ///
    /// The journal cannot be read.
    fn opened<'a>(&self, cursor: &'a mut Cursor) -> std::io::Result<&'a mut HashSet<String>> {
        if cursor.opened.is_none() {
            cursor.opened = Some(
                self.journal
                    .entries()?
                    .into_iter()
                    .filter_map(|e| match e.body {
                        Body::ThreadOpened { thread, .. } => Some(thread),
                        _ => None,
                    })
                    .collect(),
            );
        }
        Ok(cursor.opened.get_or_insert_with(HashSet::new))
    }

    /// The `thread_opened` entry of `thread` when it is not opened yet. It
    /// counts as opened now: the caller writes it with the turn that follows.
    ///
    /// # Errors
    ///
    /// The journal cannot be read: whether the thread is opened is not known,
    /// and opening it again would file a second `thread_opened`, so nothing is
    /// written for this event (fail closed).
    fn opens(&self, thread: &str, parent: &str, at: &TurnAt) -> std::io::Result<Option<Body>> {
        if !self.opened(&mut self.lock())?.insert(thread.to_string()) {
            return Ok(None);
        }
        // The engine names a lowered step `<task>__<part>`; the entry names
        // the authored task, which is what a plan's rows are matched by.
        let task = at
            .step
            .split_once("__")
            .map_or(at.step.as_str(), |(task, _)| task)
            .to_string();
        let title = at
            .item
            .as_ref()
            .map_or_else(|| task.clone(), |item| format!("{task} ({item})"));
        Ok(Some(Body::ThreadOpened {
            thread: thread.to_string(),
            parent: parent.to_string(),
            what: ThreadWhat::Step,
            opened_by: title.chars().take(MAX_TITLE).collect(),
            run: Some(self.run_id.clone()),
            step: Some(task),
            item: at.item.clone(),
            attempt: at.attempt,
            call: None,
        }))
    }

    /// Appends `records`, each once: one an earlier append wrote is skipped.
    /// A failed append is reported and the run goes on; the journal is the
    /// run's record, not a gate on it.
    ///
    /// `turns` (the run's, locked after the cursor, never before) moves to
    /// the step execution a record starts, once what the kernel published
    /// before it is queued under the one before.
    fn append(&self, records: Vec<(usize, TraceRecord)>, turns: &Mutex<Turns>) {
        let mut cursor = self.lock();
        for (index, record) in records {
            if index < cursor.recorded {
                continue;
            }
            let now = std::time::Instant::now();
            let duration_ms = cursor.observed.replace(now).map_or(0, |previous| {
                now.duration_since(previous).as_millis() as u64
            });
            cursor.follow(&record);
            {
                // What the kernel published before this record belongs to the
                // step execution that took turns until now.
                let mut turns = lock_turns(turns);
                turns.drain();
                turns.at = cursor.turn.clone();
            }
            let event = SessionEvent::Harness {
                run_id: self.run_id.clone(),
                event: harness_event(&record, duration_ms),
            };
            let Cursor {
                repositories,
                artifacts,
                held_end,
                ..
            } = &mut *cursor;
            let written = self.journal.record_event_with(&event, |folded| {
                artifacts.complete(folded);
                repositories.complete(folded);
                if self.hold_end {
                    if let Some(at) = folded
                        .iter()
                        .position(|f| matches!(f.body, Body::RunEnded { .. }))
                    {
                        *held_end = Some(folded.remove(at).body);
                    }
                }
            });
            if let Err(e) = written {
                tracing::warn!("the run's journal could not be written: {e}");
            }
            cursor.recorded = index + 1;
        }
    }
}

/// Holds a dispatch until both barriers let it go: `first`'s wait, then
/// `then`'s. The journal's barrier goes first, so a checkpoint handed over by
/// the next one never covers an entry the journal lacks.
pub(crate) fn chain(
    first: Option<DispatchBarrier>,
    then: Option<DispatchBarrier>,
) -> Option<DispatchBarrier> {
    let (Some(first), Some(then)) = (first.clone(), then.clone()) else {
        return first.or(then);
    };
    Some(Arc::new(move |state: &str, ctx: &Context| {
        match (first(state, ctx), then(state, ctx)) {
            (None, None) => None,
            (a, b) => Some(Box::pin(async move {
                if let Some(a) = a {
                    a.await;
                }
                if let Some(b) = b {
                    b.await;
                }
            })),
        }
    }))
}

/// Runs one append (blocking file I/O that ends in an `fsync`) off the async
/// workers, reporting a failure.
async fn blocking(append: impl FnOnce() -> std::io::Result<()> + Send + 'static) {
    match tokio::task::spawn_blocking(append).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => tracing::warn!("the run's journal could not be written: {e}"),
        Err(e) => tracing::warn!("the run's journal writer stopped: {e}"),
    }
}

impl HarnessRun {
    /// Records the run in `journal`: its start, each step and attempt, each
    /// gate's verdict, what it published, how it ended, and the messages and
    /// tool calls of its kernel session. A step's entries are on disk before
    /// the work after it starts (and before a checkpoint that covers them is
    /// handed over); every entry is written by the time [`Self::execute`]
    /// returns. A run resumed from its checkpoint with the same conversation's
    /// journal continues it after a second `run_started`. To have each step
    /// execution name where it ran, give the journal its environment first
    /// ([`Journal::in_environment`]).
    #[must_use]
    pub fn with_journal(mut self, journal: Journal) -> Self {
        self.journal = Some(journal);
        self
    }

    /// Runs the harness to a terminal outcome or a bound.
    ///
    /// # Errors
    ///
    /// [`CallError::Precondition`] when the run already executed;
    /// [`CallError::Infrastructure`] when the kernel session could not be
    /// built or died without the machine reporting an outcome.
    pub async fn execute(&mut self, bounds: RunOptions) -> Result<HarnessOutcome, CallError> {
        let Some(journal) = self.journal.clone() else {
            return self.execute_unjournaled(bounds).await;
        };
        let (queue, mut queued) = mpsc::unbounded_channel::<Queued>();
        let trace = Arc::new(TraceJournal {
            journal,
            run_id: self.run_id.clone(),
            hold_end: self.events.hold_end,
            cursor: Mutex::default(),
        });
        // The run owns the sending side; the writer only what it writes with.
        let turns = Arc::new(Mutex::new(Turns {
            queue: Some(queue),
            ..Turns::default()
        }));
        self.events.journal = Some(RunJournal {
            trace: Arc::clone(&trace),
            turns,
        });
        let writing = Arc::clone(&trace);
        let writer = tokio::spawn(async move {
            while let Some((event, at)) = queued.recv().await {
                let writing = Arc::clone(&writing);
                blocking(move || writing.record_turn(&event, at)).await;
            }
        });
        let result = self.execute_unjournaled(bounds).await;
        self.events.held_end = trace.lock().held_end.take();
        // Closing the queue lets the writer finish what is queued and end.
        if let Some(journal) = self.events.journal.take() {
            journal.turns().close();
        }
        if let Err(e) = writer.await {
            tracing::warn!("the run's journal writer stopped: {e}");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(step: &str, item: Option<&str>) -> TurnAt {
        TurnAt {
            step: step.into(),
            item: item.map(str::to_string),
            attempt: None,
        }
    }

    /// The journal of run `r` in `dir`, the turns reading the kernel events
    /// `observed`, and the writer queue's receiving end.
    fn trace_journal(
        dir: &std::path::Path,
        observed: broadcast::Receiver<SessionEvent>,
    ) -> (TraceJournal, Mutex<Turns>, mpsc::UnboundedReceiver<Queued>) {
        let (queue, queued) = mpsc::unbounded_channel();
        let journal =
            Journal::open(dir, "conv", sven_journal::Writer::host("host")).expect("opens");
        let trace = TraceJournal {
            journal,
            run_id: "r".into(),
            hold_end: false,
            cursor: Mutex::default(),
        };
        let turns = Mutex::new(Turns {
            at: None,
            observed: Some(observed),
            queue: Some(queue),
        });
        (trace, turns, queued)
    }

    fn item(index: u64, item: &str) -> [TraceRecord; 2] {
        [
            TraceRecord::ItemStarted {
                step: "each".into(),
                item: item.into(),
                index,
                attempt: 1,
            },
            TraceRecord::StepStarted {
                step: "each__work".into(),
                primitive: "agent".into(),
            },
        ]
    }

    /// Spec NST-1: an event the kernel published during item `a`'s turn is
    /// filed on `a`'s thread, even when the host relays it only after the
    /// trace recorded that item `b` started (a loaded machine).
    #[test]
    fn a_turn_relayed_after_the_next_item_started_stays_on_its_own_thread() {
        let dir = tempfile::tempdir().unwrap();
        let (kernel, observed) = broadcast::channel(16);
        let (trace, turns, mut queued) = trace_journal(dir.path(), observed);
        let records = item(0, "a").into_iter().chain(item(1, "b")).enumerate();
        let mut records: Vec<(usize, TraceRecord)> = records.collect();
        let item_b = records.split_off(2);
        trace.append(records, &turns);

        kernel
            .send(SessionEvent::NoteFiled("a's turn".into()))
            .unwrap();
        // The barrier records b's start before anyone relayed a's turn.
        trace.append(item_b, &turns);
        kernel
            .send(SessionEvent::NoteFiled("b's turn".into()))
            .unwrap();
        lock_turns(&turns).close();
        while let Ok((event, at)) = queued.try_recv() {
            trace.record_turn(&event, at).unwrap();
        }

        let thread_of = |text: &str| {
            trace
                .journal
                .entries()
                .unwrap()
                .into_iter()
                .find(|e| format!("{:?}", e.body).contains(text))
                .map(|e| e.thread)
                .unwrap_or_else(|| panic!("{text} is journaled"))
        };
        assert_eq!(
            thread_of("a's turn"),
            step_thread("r", &at("each__work", Some("a")))
        );
        assert_eq!(
            thread_of("b's turn"),
            step_thread("r", &at("each__work", Some("b")))
        );
    }

    /// Spec NST-1: one thread per step execution, so no two executions share
    /// a name, whatever characters their steps and items hold.
    #[test]
    fn two_step_executions_never_share_a_thread_name() {
        let names = [
            step_thread("r1", &at("a-b", Some("c"))),
            step_thread("r1", &at("a", Some("b-c"))),
            step_thread("r1", &at("a b", None)),
            step_thread("r1", &at("a-b", None)),
            step_thread("r1", &at("a_b", None)),
            step_thread("r1", &at("a", Some("b"))),
            step_thread("r2", &at("a", Some("b"))),
        ];
        let distinct: HashSet<&String> = names.iter().collect();
        assert_eq!(distinct.len(), names.len(), "{names:?}");
        assert!(names.iter().all(|n| n
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')));
        let long = step_thread("r1", &at(&"x".repeat(300), None));
        assert!(long.len() <= STEP_THREAD_MAX);
        assert_ne!(
            long,
            step_thread("r1", &at(&format!("{}y", "x".repeat(300)), None))
        );
    }
}
