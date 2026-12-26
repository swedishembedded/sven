// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that keep the
// whole output of every command without filling memory or disk, for its
// clients. If your team needs expertise in durable capture of long-running
// programs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The whole output of a command, kept as it is written.
//!
//! A tool that shows the model only part of what a command wrote hands every
//! byte to an [`OutputWriter`] too. The first [`INLINE_LIMIT`] bytes wait in
//! memory; a longer output goes to a spool file beside the conversation's
//! payloads ([`crate::spool`]), which becomes a payload by being renamed.
//!
//! There is no limit on a record. What is protected is the disk: an output
//! stops being kept when the file system has less than a given room left
//! ([`CommandOutputs::leaving_free`]). It is still counted to its end, and
//! the entry says how much of it is kept and why
//! (`sven_vocab::OutputCut`).
//!
//! Where it ends up depends on how the command ended:
//!
//! - It returned its result ([`OutputWriter::finish`]): the result carries
//!   the output ([`KeptOutput::attach`]) and it is the `output` of the call's
//!   `tool_result`.
//! - The writer was dropped: the command was cut off, or ran in the
//!   background and has no result of its own. The writer then records what
//!   was written as a `command_output` entry.

use std::any::Any;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::body::INLINE_LIMIT;
use crate::kept::{Answer, Captured, CapturedText, KeptOutput};
use crate::live::{ClosingGuard, OpenGuard};
use crate::reader::JournalReader;
use crate::spool::Spool;
use crate::writer::{Journal, WeakJournal};

/// Room a file system keeps unless [`CommandOutputs::leaving_free`] says
/// otherwise.
pub const DEFAULT_MIN_FREE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// The room is asked for at most after this many bytes, or this long.
const MEASURE_BYTES: u64 = 8 * 1024 * 1024;
const MEASURE_EVERY: Duration = Duration::from_secs(1);

type Tell = Arc<dyn Fn(String) + Send + Sync>;
type Measure = Arc<dyn Fn(&Path) -> std::io::Result<u64> + Send + Sync>;

/// Where the commands of a conversation keep their whole output. Holds the
/// journal weakly: it keeps no journal open that its session let go.
#[derive(Clone)]
pub struct CommandOutputs {
    journal: WeakJournal,
    min_free: u64,
    tell: Tell,
    measure: Measure,
}

impl std::fmt::Debug for CommandOutputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandOutputs")
            .field("min_free", &self.min_free)
            .finish_non_exhaustive()
    }
}

impl CommandOutputs {
    pub(crate) fn of(journal: WeakJournal) -> Self {
        Self {
            journal,
            min_free: DEFAULT_MIN_FREE_BYTES,
            tell: Arc::new(|_| {}),
            measure: Arc::new(|dir| Ok(sven_roots::disk_space(dir)?.available)),
        }
    }

    /// Stops keeping an output when its file system has less than `bytes`
    /// available.
    #[must_use]
    pub fn leaving_free(mut self, bytes: u64) -> Self {
        self.min_free = bytes;
        self
    }

    /// Has `tell` called, once per open journal, when an output stops being
    /// kept: what the person is told. It must not block.
    #[must_use]
    pub fn telling(mut self, tell: impl Fn(String) + Send + Sync + 'static) -> Self {
        self.tell = Arc::new(tell);
        self
    }

    /// Asks `measure` for the bytes available instead of the system; tests
    /// own a full disk with it.
    #[must_use]
    pub fn measuring(
        mut self,
        measure: impl Fn(&Path) -> std::io::Result<u64> + Send + Sync + 'static,
    ) -> Self {
        self.measure = Arc::new(measure);
        self
    }

    /// Starts keeping the output of the call `call_id` of `tool`, which
    /// belongs to the thread and the answer being written now. `None` when
    /// the journal is no longer open.
    #[must_use]
    pub fn open(&self, call_id: &str, tool: &str) -> Option<OutputWriter> {
        let journal = self.journal.upgrade()?;
        let dir = journal.reader().dir();
        let state = Arc::new(Mutex::new(State {
            held: Vec::new(),
            worker: None,
            command: None,
            dir: dir.clone(),
        }));
        let running = Arc::downgrade(&state);
        let open = OpenGuard::new(move || {
            if let Some(state) = running.upgrade() {
                lock(&state).record_by_itself();
            }
        });
        lock(&state).command = Some(Command {
            thread: journal.thread(),
            answer: journal.current_answer(),
            journal,
            dir,
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            outputs: self.clone(),
            _open: open,
        });
        Some(OutputWriter { state })
    }
}

impl Journal {
    /// Where the commands of this conversation keep their whole output. It
    /// does not keep the journal open.
    #[must_use]
    pub fn command_outputs(&self) -> CommandOutputs {
        CommandOutputs::of(self.downgrade())
    }

    /// What the tools of a session of this conversation are given.
    #[must_use]
    pub fn for_tools(&self) -> ToolJournal {
        ToolJournal {
            reader: self.reader(),
            outputs: self.command_outputs(),
        }
    }
}

/// What a session's tools have of its conversation's journal. Neither part
/// keeps it open.
#[derive(Debug, Clone)]
pub struct ToolJournal {
    /// Earlier entries, to recall by id.
    pub reader: JournalReader,
    /// The whole output of commands, to keep.
    pub outputs: CommandOutputs,
}

/// The command whose output is kept.
struct Command {
    journal: Journal,
    thread: String,
    answer: Option<String>,
    dir: PathBuf,
    call_id: String,
    tool: String,
    outputs: CommandOutputs,
    _open: OpenGuard,
}

impl Command {
    /// Records `output` as an entry of its own.
    fn record(self, output: Captured) {
        if output.total == 0 {
            return;
        }
        let recorded = self.journal.record_command_output(
            &self.thread,
            self.answer.as_deref(),
            self.call_id,
            self.tool,
            output,
        );
        if let Err(e) = recorded {
            (self.outputs.tell)(format!(
                "The output of a command could not be recorded: {e}"
            ));
        }
    }
}

/// A piece of output on its way to the spool, with whatever is to be dropped
/// once it is written (the caller's permit for its bytes).
type Piece = (Vec<u8>, Box<dyn Any + Send>);

enum Message {
    Piece(Piece),
    /// The command returned its result: the output goes to the slot.
    Returned(Answer),
    /// It has no result to go with: the output is recorded by itself.
    Dropped(ClosingGuard),
}

struct State {
    /// The output so far, while it is short enough to stay in the entry.
    held: Vec<u8>,
    /// Where the output goes since it is not.
    worker: Option<Sender<Message>>,
    /// Until the worker has it, or the writer is done.
    command: Option<Command>,
    /// The conversation's directory.
    dir: PathBuf,
}

/// Takes the output of one command as it is written.
///
/// [`Self::write`] never waits. What bounds the memory is the caller's: each
/// piece carries a value that is dropped once the piece is written.
pub struct OutputWriter {
    state: Arc<Mutex<State>>,
}

impl OutputWriter {
    /// Keeps `bytes`; `until_written` is dropped when they have left memory.
    pub fn write(&self, bytes: Vec<u8>, until_written: impl Any + Send) {
        let mut state = lock(&self.state);
        if state.worker.is_none() {
            if state.held.len() + bytes.len() <= INLINE_LIMIT {
                state.held.extend_from_slice(&bytes);
                return;
            }
            let Some(command) = state.command.take() else {
                return;
            };
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = tx.send(Message::Piece((
                std::mem::take(&mut state.held),
                Box::new(()),
            )));
            // Without a thread the receiver is gone: the output is not kept,
            // and `finish` says so.
            let _ = std::thread::Builder::new()
                .name("command-output".into())
                .spawn(move || keep(command, &rx));
            state.worker = Some(tx);
        }
        if let Some(worker) = &state.worker {
            let _ = worker.send(Message::Piece((bytes, Box::new(until_written))));
        }
    }

    /// The command ended and returns its result: its output, for that
    /// result. Nothing waits here; the journal waits for the last of it when
    /// it records the result.
    #[must_use]
    pub fn finish(self) -> Arc<KeptOutput> {
        let mut state = lock(&self.state);
        let kept = Arc::new(KeptOutput::default());
        match state.worker.take() {
            None => {
                let held = std::mem::take(&mut state.held);
                // Without a command it is recorded by itself already.
                let ours = state.command.take().is_some();
                kept.set(ours.then(|| Captured::short(&held)));
            }
            Some(worker) => {
                // Answered with nothing if the worker is gone.
                let _ = worker.send(Message::Returned(Answer(Arc::clone(&kept))));
            }
        }
        drop(state);
        kept
    }
}

impl Drop for OutputWriter {
    fn drop(&mut self) {
        lock(&self.state).record_by_itself();
    }
}

impl State {
    /// Unless the command returned its result: what was written becomes an
    /// entry of its own, and nothing after it is kept.
    fn record_by_itself(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.send(Message::Dropped(ClosingGuard::new(&self.dir)));
            return;
        }
        let Some(command) = self.command.take() else {
            return;
        };
        let held = std::mem::take(&mut self.held);
        if held.is_empty() {
            return;
        }
        // Recording ends in an fsync, and this may be an async worker.
        let closing = ClosingGuard::new(&self.dir);
        let _ = std::thread::Builder::new()
            .name("command-output".into())
            .spawn(move || {
                command.record(Captured::short(&held));
                drop(closing);
            });
    }
}

/// The worker of one long output. Writing comes first, so the command waits
/// for the disk and never for the digest, which takes the idle moments and
/// what is left at the end.
fn keep(command: Command, rx: &Receiver<Message>) {
    let mut keeper = Keeper::new(&command);
    loop {
        let message = if keeper.digest_behind() {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    keeper.digest_some();
                    continue;
                }
                received => received.ok(),
            }
        } else {
            rx.recv().ok()
        };
        match message {
            Some(Message::Piece((bytes, until_written))) => {
                keeper.take(&bytes);
                drop(until_written);
            }
            Some(Message::Returned(answer)) => {
                // The result is recorded by whoever holds the journal.
                drop(command);
                answer.0.set(Some(keeper.finish()));
                return;
            }
            Some(Message::Dropped(closing)) => {
                command.record(keeper.finish());
                drop(closing);
                return;
            }
            // A writer always says how it ended.
            None => return,
        }
    }
}

/// An output being kept, until the disk runs low or refuses.
struct Keeper {
    /// The first bytes, which an entry holds when no file could be started.
    head: Vec<u8>,
    spool: Option<Spool>,
    dir: PathBuf,
    outputs: CommandOutputs,
    told: Arc<std::sync::atomic::AtomicBool>,
    total: u64,
    kept: u64,
    stopped: Option<String>,
    /// When the room was last asked for, and how much was kept then.
    measured: Option<(Instant, u64)>,
}

impl Keeper {
    fn new(command: &Command) -> Self {
        Self {
            head: Vec::new(),
            spool: None,
            dir: command.dir.clone(),
            outputs: command.outputs.clone(),
            told: command.journal.told_low_disk(),
            total: 0,
            kept: 0,
            stopped: None,
            measured: None,
        }
    }

    fn take(&mut self, bytes: &[u8]) {
        self.total += bytes.len() as u64;
        if self.spool.is_none() {
            let room = INLINE_LIMIT.saturating_sub(self.head.len());
            self.head.extend_from_slice(&bytes[..room.min(bytes.len())]);
        }
        if self.stopped.is_some() {
            return;
        }
        if let Err(why) = self.write(bytes) {
            self.stop(why);
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.check_room()?;
        if self.spool.is_none() {
            self.spool = Some(Spool::create(&self.dir).map_err(|e| refused(&e))?);
        }
        if let Some(spool) = &mut self.spool {
            spool.write(bytes).map_err(|e| refused(&e))?;
        }
        self.kept += bytes.len() as u64;
        Ok(())
    }

    /// Whether the file system still has the room that is to stay free.
    fn check_room(&mut self) -> Result<(), String> {
        let due = self.measured.is_none_or(|(at, kept)| {
            self.kept - kept >= MEASURE_BYTES || at.elapsed() >= MEASURE_EVERY
        });
        if !due {
            return Ok(());
        }
        let available = (self.outputs.measure)(&self.dir)
            .map_err(|e| format!("not kept: the room on the disk is not known: {e}"))?;
        if available < self.outputs.min_free {
            return Err(format!(
                "not kept: the disk of the conversation's record had less than {} MiB free \
                 (journal.min_free_disk_mb)",
                self.outputs.min_free / (1024 * 1024)
            ));
        }
        self.measured = Some((Instant::now(), self.kept));
        Ok(())
    }

    fn stop(&mut self, why: String) {
        use std::sync::atomic::Ordering;
        if !self.told.swap(true, Ordering::Relaxed) {
            (self.outputs.tell)(format!(
                "The conversation's record no longer keeps the whole output of long commands. {}. \
                 The commands go on, and the record says how much of each it holds.",
                sentence(&why)
            ));
        }
        self.stopped = Some(why);
    }

    fn digest_behind(&self) -> bool {
        self.stopped.is_none() && self.spool.as_ref().is_some_and(Spool::digest_behind)
    }

    /// Hashes one step of what is written.
    fn digest_some(&mut self) {
        let hashed = self.spool.as_mut().map_or(Ok(()), Spool::digest_some);
        if let Err(e) = hashed {
            // Read again at the end, where a failure loses all but the head.
            self.stop(format!("not kept: it cannot be read back: {e}"));
        }
    }

    fn finish(mut self) -> Captured {
        let (text, kept, stopped) = match self.spool.take().map(Spool::finish) {
            Some(Ok(file)) => (CapturedText::Spooled(file), self.kept, self.stopped),
            failed => {
                let why = failed.and_then(Result::err).map(|e| refused(&e));
                let head = String::from_utf8_lossy(&self.head).into_owned();
                (
                    CapturedText::Short(head),
                    self.head.len() as u64,
                    self.stopped.or(why),
                )
            }
        };
        Captured {
            text,
            total: self.total,
            kept,
            stopped,
        }
    }
}

fn refused(e: &std::io::Error) -> String {
    format!("not kept: the disk refused it: {e}")
}

/// `why` as a sentence of its own.
fn sentence(why: &str) -> String {
    let why = why.strip_prefix("not kept: ").unwrap_or(why);
    let mut chars = why.chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
