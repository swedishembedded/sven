// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for keeping one durable record of
// an agent conversation that every view is rebuilt from, for its clients. If
// your team needs expertise in event-sourced agent records then you can
// procure our services by sending an email to info@swedishembedded.com.
//! [`Journal`]: the handle a session writes its journal through. It joins the
//! store, the fold and who is writing, and is shared (cloned) by everything
//! that records into one conversation.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use sven_vocab::{OutputCut, SessionEvent};

use crate::body::{Body, Content, ContextCause, Environment, Role};
use crate::chat::{shown_entries, thread_entries};
use crate::entry::{Entry, Writer, WriterKind, MAIN_THREAD};
use crate::fold::{EventFold, Folded};
use crate::id::EntryId;
use crate::kept::{Captured, KeptOutput};
use crate::raw::{Fact, RawEntry, Rebased};
use crate::reader::JournalReader;
use crate::store::JournalFile;

/// What a journal reads the time from, in milliseconds since the Unix epoch.
/// Tests own it; production reads the system clock.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

fn system_clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

struct Shared {
    file: JournalFile,
    fold: EventFold,
    /// Persons' messages another writer (the server) recorded and relayed
    /// as input, not yet reached: each is not recorded a second time.
    relayed: usize,
    /// The last entry whose message [`Journal::person_message_relayed`] took.
    taken: u64,
    /// The calls whose approval another writer decided and recorded.
    decided: HashSet<String>,
}

/// Which answer the entries being written belong to.
#[derive(Debug, Default)]
struct Answering {
    current: Option<String>,
    /// The answer of the message handed to the running turn to steer it:
    /// current from where the turn takes it.
    steered: Option<String>,
}

/// A conversation's journal, open for one writer. Cheap to clone; every
/// clone appends to the same file in one order, on the same thread: a
/// [`Self::fork`] moves every clone to the new thread, so whatever holds one
/// (a session's event stream, its controller) follows the conversation onto
/// its branch. [`Self::on_thread`] gives a handle of a thread of its own.
/// Appends do blocking file I/O (each ends with an `fsync`): call them from a
/// blocking context in async code.
#[derive(Clone)]
pub struct Journal {
    shared: Arc<Mutex<Shared>>,
    thread: Arc<Mutex<String>>,
    answering: Arc<Mutex<Answering>>,
    writer: Writer,
    clock: Clock,
    /// The person was told that the disk is too full to keep an output.
    told_low_disk: Arc<AtomicBool>,
}

/// A [`Journal`] that does not keep it open.
#[derive(Clone)]
pub(crate) struct WeakJournal {
    shared: Weak<Mutex<Shared>>,
    thread: Arc<Mutex<String>>,
    answering: Arc<Mutex<Answering>>,
    writer: Writer,
    clock: Clock,
    told_low_disk: Arc<AtomicBool>,
}

impl WeakJournal {
    /// The journal, while anything else keeps it open.
    pub(crate) fn upgrade(&self) -> Option<Journal> {
        Some(Journal {
            shared: self.shared.upgrade()?,
            thread: Arc::clone(&self.thread),
            answering: Arc::clone(&self.answering),
            writer: self.writer.clone(),
            clock: Arc::clone(&self.clock),
            told_low_disk: Arc::clone(&self.told_low_disk),
        })
    }
}

impl std::fmt::Debug for Journal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Journal")
            .field("thread", &self.thread)
            .field("writer", &self.writer)
            .finish_non_exhaustive()
    }
}

impl Journal {
    /// Opens `conversation`'s journal under `root` for `writer`, on the main
    /// thread.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::open`].
    pub fn open(root: &Path, conversation: &str, writer: Writer) -> std::io::Result<Self> {
        // Not waited for: it looks at every conversation there is.
        let every = root.to_path_buf();
        let _ = std::thread::Builder::new()
            .name("spool-sweep".into())
            .spawn(move || crate::spool::sweep_root(&every));
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared {
                file: JournalFile::open(root, conversation)?,
                fold: EventFold::default(),
                relayed: 0,
                taken: 0,
                decided: HashSet::new(),
            })),
            thread: Arc::new(Mutex::new(MAIN_THREAD.to_string())),
            answering: Arc::default(),
            writer,
            clock: Arc::new(system_clock),
            told_low_disk: Arc::default(),
        })
    }

    /// This journal, without keeping it open.
    pub(crate) fn downgrade(&self) -> WeakJournal {
        WeakJournal {
            shared: Arc::downgrade(&self.shared),
            thread: Arc::clone(&self.thread),
            answering: Arc::clone(&self.answering),
            writer: self.writer.clone(),
            clock: Arc::clone(&self.clock),
            told_low_disk: Arc::clone(&self.told_low_disk),
        }
    }

    pub(crate) fn told_low_disk(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.told_low_disk)
    }

    /// The answer the entries being written name.
    pub(crate) fn current_answer(&self) -> Option<String> {
        self.answer_after(None)
    }

    /// Records the output `kept` of a command whose call has no result that
    /// holds it, on `thread` and in `answer` as they were when it started.
    pub(crate) fn record_command_output(
        &self,
        thread: &str,
        answer: Option<&str>,
        call_id: String,
        tool: String,
        kept: Captured,
    ) -> std::io::Result<()> {
        let at = (self.clock)();
        let mut shared = self.lock();
        let (output, cut) = shared.file.keep_output(kept);
        let body = Body::CommandOutput {
            call_id,
            tool,
            output: output.unwrap_or_else(|| Content::text("")),
            cut,
        };
        shared
            .file
            .append_in(thread, &self.writer, at, answer, vec![body])
            .map(drop)
    }

    /// The same journal, reading the time from `clock`.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The same journal, recording `environment` on every step execution
    /// its events start (RUN-8).
    #[must_use]
    pub fn in_environment(self, environment: Environment) -> Self {
        self.lock().fold = EventFold::in_environment(environment);
        self
    }

    /// A handle that writes to `thread` of the same conversation, in no
    /// answer of this one's.
    #[must_use]
    pub fn on_thread(&self, thread: impl Into<String>) -> Self {
        Self {
            thread: Arc::new(Mutex::new(thread.into())),
            answering: Arc::default(),
            ..self.clone()
        }
    }

    /// Has `hook` called after every append to the conversation's file, from
    /// whichever clone made it; see [`JournalFile::on_appended`].
    pub fn on_appended(&self, hook: impl Fn() + Send + Sync + 'static) {
        self.lock().file.on_appended(hook);
    }

    fn answer_state(&self) -> std::sync::MutexGuard<'_, Answering> {
        self.answering
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// A turn starts as the answer `answer`: every entry from here names it,
    /// until the turn ends (`TurnComplete`, `Aborted`) or a steering message
    /// it takes starts another. Shared by every clone on this thread.
    pub fn answering(&self, answer: Option<String>) {
        *self.answer_state() = Answering {
            current: answer,
            steered: None,
        };
    }

    /// A message was handed to the running turn to steer it, as the answer
    /// `answer`: the entries from where the turn takes it (`Steered`) name
    /// that answer. A later one replaces it: the turn takes all at once and
    /// goes on as the last one's answer.
    pub fn steering(&self, answer: Option<String>) {
        self.answer_state().steered = answer;
    }

    /// The answer the next entry names, after `event` (when one is given)
    /// moved it.
    fn answer_after(&self, event: Option<&SessionEvent>) -> Option<String> {
        let mut state = self.answer_state();
        match event {
            Some(SessionEvent::Steered { .. }) => {
                if let Some(steered) = state.steered.take() {
                    state.current = Some(steered);
                }
            }
            Some(SessionEvent::TurnComplete | SessionEvent::Aborted { .. }) => {
                let ended = state.current.take();
                state.steered = None;
                return ended;
            }
            _ => {}
        }
        state.current.clone()
    }

    /// The thread this handle (and every clone of it) writes to.
    #[must_use]
    pub fn thread(&self) -> String {
        self.thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Forks the thread this handle writes to after its first `keep`
    /// conversation entries (the person's and the model's messages, tool
    /// calls and tool results, as the thread shows them ([`shown_entries`]:
    /// replaced versions and withdrawn entries left out, its parent's
    /// included), writes the `thread_forked` entry that opens the new thread,
    /// and moves this handle and every clone of it there. The new thread is
    /// named `t<n>`, `n` the number of that entry, so no two are alike.
    /// `keep` past the thread's end keeps all of it.
    ///
    /// # Errors
    ///
    /// The journal cannot be read or appended to; the handle stays where it
    /// was.
    pub fn fork(&self, keep: usize) -> std::io::Result<String> {
        let mut shared = self.lock();
        let parent = self.thread();
        let entries = shared.file.entries()?;
        let conversational: Vec<&Entry> = shown_entries(&entries, &parent)
            .into_iter()
            .filter(|e| {
                matches!(
                    e.body,
                    Body::Message { .. } | Body::ToolCall { .. } | Body::ToolResult { .. }
                )
            })
            .collect();
        let after = keep
            .checked_sub(1)
            .and_then(|last| conversational.get(last).or(conversational.last()))
            .map(|e| e.id());
        let thread = format!("t{}", shared.file.next_seq());
        let fork = Body::ThreadForked {
            thread: thread.clone(),
            from_thread: parent,
            after,
        };
        let at = (self.clock)();
        shared.file.append(&thread, &self.writer, at, vec![fork])?;
        *self.thread.lock().unwrap_or_else(PoisonError::into_inner) = thread.clone();
        Ok(thread)
    }

    /// The conversation it records.
    #[must_use]
    pub fn conversation(&self) -> String {
        self.lock().file.conversation().to_string()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `bytes` beside the journal and answers the digest an entry
    /// names them by; see [`JournalFile::keep`].
    ///
    /// # Errors
    ///
    /// As [`JournalFile::keep`].
    pub fn keep(&self, bytes: &[u8]) -> std::io::Result<String> {
        self.lock().file.keep(bytes)
    }

    /// Appends one entry.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record(&self, body: Body) -> std::io::Result<Entry> {
        let answer = self.answer_after(None);
        self.record_in_answer(body, answer)
    }

    /// Appends one entry that names the answer `answer` (what the host did
    /// with the input of that answer), whichever answer is being written.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record_in_answer(&self, body: Body, answer: Option<String>) -> std::io::Result<Entry> {
        let at = (self.clock)();
        let mut shared = self.lock();
        // Read under the journal's lock: a fork moves the thread under it.
        let thread = self.thread();
        let mut written =
            shared
                .file
                .append_in(&thread, &self.writer, at, answer.as_deref(), vec![body])?;
        let entry = written.remove(0);
        self.append_flags(
            &mut shared,
            at,
            answer.as_deref(),
            std::slice::from_ref(&entry),
        )?;
        Ok(entry)
    }

    /// Appends facts another writer decided (a server's `journal_append`),
    /// each exactly as written, in order. A fact already in the journal (the
    /// same writer, thread, time and body: one delivered again) is not
    /// appended twice. A person's message among them was relayed as input
    /// too, so the session does not record it again
    /// ([`Self::person_message_relayed`]); nor an approval they decided
    /// ([`Self::decided_elsewhere`]). Returns what was appended.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append_facts`].
    pub fn append_facts(&self, facts: Vec<Fact>) -> std::io::Result<Vec<RawEntry>> {
        let mut shared = self.lock();
        let kept = shared.file.raw_entries()?;
        let fresh: Vec<Fact> = facts
            .into_iter()
            .filter(|fact| {
                !kept.iter().any(|e| {
                    e.writer == fact.writer
                        && e.thread == fact.thread
                        && e.at_ms == fact.at_ms
                        && e.body == fact.body
                })
            })
            .collect();
        let person = fresh
            .iter()
            .any(|fact| fact.body.get("role").and_then(serde_json::Value::as_str) == Some("user"));
        let decided: Vec<String> = fresh
            .iter()
            .filter(|fact| {
                fact.body.get("kind").and_then(serde_json::Value::as_str)
                    == Some("approval_answered")
            })
            .filter_map(|fact| fact.body.get("call_id").and_then(serde_json::Value::as_str))
            .map(str::to_string)
            .collect();
        let written = shared.file.append_facts(fresh)?;
        if person {
            shared.relayed += 1;
        }
        shared.decided.extend(decided);
        Ok(written)
    }

    /// Whether the person's message `words`, which the session is about to
    /// record, was already recorded by the writer that relayed it; takes it
    /// if so. Relayed facts are counted. A message that came with the
    /// server's own journal (it was recorded before this host held the
    /// conversation, or before a restart) is the one whose words these are,
    /// while nothing has answered it.
    #[must_use]
    pub fn person_message_relayed(&self, words: &str) -> bool {
        let thread = self.thread();
        let mut shared = self.lock();
        let waiting = shared.file.raw_entries().ok().and_then(|entries| {
            entries
                .into_iter()
                .rev()
                .filter(|e| e.thread == thread)
                .find_map(|e| match e.typed_body() {
                    Body::Message { role, content, .. } => Some((e, role, content)),
                    _ => None,
                })
                .filter(|(e, role, _)| {
                    *role == Role::User
                        && e.writer.kind == WriterKind::Server
                        && e.seq > shared.taken
                })
                .map(|(e, _, content)| (e.seq, content))
        });
        let relayed = shared.relayed > 0;
        shared.relayed = shared.relayed.saturating_sub(1);
        match waiting {
            Some((seq, content)) if relayed || content == Content::text(words) => {
                shared.taken = seq;
                true
            }
            _ => relayed,
        }
    }

    /// Whether another writer recorded the decision on call `call_id`.
    #[must_use]
    pub fn decided_elsewhere(&self, call_id: &str) -> bool {
        self.lock().decided.contains(call_id)
    }

    /// Appends entries another writer numbered, exactly as they are
    /// ([`JournalFile::adopt`]).
    ///
    /// # Errors
    ///
    /// As [`JournalFile::adopt`].
    pub fn adopt(&self, entries: &[RawEntry]) -> std::io::Result<()> {
        self.lock().file.adopt(entries)
    }

    /// Rebases the journal on the server's ([`JournalFile::rebase`]).
    ///
    /// # Errors
    ///
    /// As [`JournalFile::rebase`].
    pub fn rebase(
        &self,
        confirmed: u64,
        server: &[RawEntry],
        drop: Option<u64>,
    ) -> std::io::Result<Rebased> {
        self.lock().file.rebase(confirmed, server, drop)
    }

    /// Every entry, each body as written.
    ///
    /// # Errors
    ///
    /// As [`crate::read`].
    pub fn raw_entries(&self) -> std::io::Result<Vec<RawEntry>> {
        self.lock().file.raw_entries()
    }

    /// The number of the last entry (0 when it has none).
    #[must_use]
    pub fn last_seq(&self) -> u64 {
        self.lock().file.next_seq() - 1
    }

    /// Appends what `event` adds to the journal (often nothing: a delta).
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record_event(&self, event: &SessionEvent) -> std::io::Result<Vec<Entry>> {
        self.record_event_with(event, |_| {})
    }

    /// [`Self::record_event`], letting `complete` add what the writer knows
    /// and the event does not (the repositories a step used) to the bodies,
    /// or bodies of its own after them, before they are written.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record_event_with(
        &self,
        event: &SessionEvent,
        complete: impl FnOnce(&mut Vec<Folded>),
    ) -> std::io::Result<Vec<Entry>> {
        self.record_event_on(None, event, complete)
    }

    /// [`Self::record_event_with`] for an event of another thread than the
    /// one this handle writes to: `thread` is where the event's own entries
    /// go, and the parent of a thread that the event opens. A separate
    /// agent's turns in a loop step are written so (SL-SPEC-014 NST-1).
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record_event_in(
        &self,
        thread: &str,
        event: &SessionEvent,
        complete: impl FnOnce(&mut Vec<Folded>),
    ) -> std::io::Result<Vec<Entry>> {
        self.record_event_on(Some(thread), event, complete)
    }

    fn record_event_on(
        &self,
        on: Option<&str>,
        event: &SessionEvent,
        complete: impl FnOnce(&mut Vec<Folded>),
    ) -> std::io::Result<Vec<Entry>> {
        let written = self.append_event(on, event, complete);
        // Not written, it never will be: nobody waits for it either.
        if let SessionEvent::ToolCallFinished { call_id, .. } = event {
            self.lock().file.reader().due().settle(call_id);
        }
        written
    }

    fn append_event(
        &self,
        on: Option<&str>,
        event: &SessionEvent,
        complete: impl FnOnce(&mut Vec<Folded>),
    ) -> std::io::Result<Vec<Entry>> {
        // The output of a long command is on disk before the result that
        // names it is written, and nothing else waits for it.
        if let SessionEvent::ResultShown {
            record: Some(record),
            ..
        } = event
        {
            if let Some(whole) = KeptOutput::of(record) {
                whole.wait();
            }
        }
        let mut shared = self.lock();
        let thread = on.map_or_else(|| self.thread(), str::to_string);
        let answer = self.answer_after(Some(event));
        let person = matches!(
            event,
            SessionEvent::UserMessage(_) | SessionEvent::Steered { .. }
        );
        if person && shared.relayed > 0 {
            shared.relayed -= 1;
            return Ok(Vec::new());
        }
        let whole = match event {
            SessionEvent::ToolCallFinished { call_id, .. } => shared.fold.whole_output(call_id),
            _ => None,
        };
        let mut folded = shared.fold.observe(event, &thread);
        if folded.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(whole) = whole.and_then(|whole| whole.take()) {
            let kept = shared.file.keep_output(whole);
            for f in &mut folded {
                hold_whole_output(&mut f.body, &kept);
            }
        }
        complete(&mut folded);
        if folded.iter().any(|f| is_compaction(&f.body)) {
            let entries = shared.file.entries()?;
            for f in &mut folded {
                close_segment(&entries, &f.thread, &mut f.body);
            }
        }
        let at = (self.clock)();
        // Consecutive bodies of one thread go in one write.
        let mut written = Vec::with_capacity(folded.len());
        let mut folded = folded.into_iter().peekable();
        while let Some(first) = folded.next() {
            let mut bodies = vec![first.body];
            while let Some(next) = folded.next_if(|f| f.thread == first.thread) {
                bodies.push(next.body);
            }
            written.extend(shared.file.append_in(
                &first.thread,
                &self.writer,
                at,
                answer.as_deref(),
                bodies,
            )?);
        }
        let flags = self.append_flags(&mut shared, at, answer.as_deref(), &written)?;
        written.extend(flags);
        Ok(written)
    }

    /// Appends the flags that `written` call for (DIA-1,
    /// [`crate::flag_for`]), each after them on its entry's thread.
    fn append_flags(
        &self,
        shared: &mut Shared,
        at: u64,
        answer: Option<&str>,
        written: &[Entry],
    ) -> std::io::Result<Vec<Entry>> {
        let mut flags = Vec::new();
        for entry in written {
            if let Some(flag) = crate::flags::flag_for(entry) {
                flags.extend(shared.file.append_in(
                    &entry.thread,
                    &self.writer,
                    at,
                    answer,
                    vec![flag],
                )?);
            }
        }
        Ok(flags)
    }

    /// Whether `event` adds anything to the journal, ends the answer its
    /// entries name or changes what the next entry says (a request's token
    /// counts give the context use the turn's end records), without
    /// recording it: lets an async caller skip a blocking hop for a delta.
    #[must_use]
    pub fn journals(event: &SessionEvent) -> bool {
        !EventFold::is_live_only(event)
            || matches!(
                event,
                SessionEvent::TurnComplete
                    | SessionEvent::Aborted { .. }
                    | SessionEvent::TokenUsage { .. }
            )
    }

    /// Every entry, in order.
    ///
    /// # Errors
    ///
    /// As [`crate::read`].
    pub fn entries(&self) -> std::io::Result<Vec<Entry>> {
        self.lock().file.entries()
    }

    /// The entry `id` names.
    ///
    /// # Errors
    ///
    /// As [`crate::read`].
    pub fn get(&self, id: &EntryId) -> std::io::Result<Option<Entry>> {
        self.lock().file.get(id)
    }

    /// A reader of this journal, which takes no lock: for recall beside the
    /// writer, and after it is gone.
    #[must_use]
    pub fn reader(&self) -> JournalReader {
        self.lock().file.reader()
    }

    /// The text `content` stands for, as kept.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::content`].
    pub fn content(&self, content: &Content) -> std::io::Result<Option<String>> {
        self.lock().file.content(content)
    }
}

/// Makes the whole output the `output` of the result `body`, and what the
/// tool returned what the model was shown. What is still cut is what the
/// record lacks, not what the tool left out.
fn hold_whole_output(body: &mut Body, (whole, lacks): &(Option<Content>, Option<OutputCut>)) {
    let Body::ToolResult {
        output, shown, cut, ..
    } = body
    else {
        return;
    };
    match whole {
        Some(whole) => {
            let returned = std::mem::replace(output, whole.clone());
            shown.get_or_insert(returned);
            cut.clone_from(lacks);
        }
        // The part the tool returned is all there is.
        None => {
            if let (Some(cut), Some(lacks)) = (cut, lacks) {
                cut.rest.clone_from(&lacks.rest);
            }
        }
    }
}

fn is_compaction(body: &Body) -> bool {
    matches!(
        body,
        Body::ContextTransition {
            cause: ContextCause::Compaction { .. },
            ..
        }
    )
}

/// Completes a compaction's transition from what `thread` holds so far
/// (CTX-2): the segment it opens, one past the highest the thread has seen
/// (segments are numbered from 1), and, as the entries its summary stands
/// for, the messages and tool results since the thread's last compaction.
/// Nothing is removed: the entries it names stay in the journal.
fn close_segment(entries: &[Entry], thread: &str, body: &mut Body) {
    if !is_compaction(body) {
        return;
    }
    let Body::ContextTransition { segment, refs, .. } = body else {
        return;
    };
    let read = thread_entries(entries, thread);
    let highest = read
        .iter()
        .filter_map(|e| match e.body {
            Body::ContextTransition { segment, .. } => segment,
            _ => None,
        })
        .max()
        .unwrap_or(1);
    segment.get_or_insert(highest + 1);
    if refs.is_empty() {
        // What the summary stands for is what the thread shows: a replaced
        // version is no part of the conversation any more.
        let read = shown_entries(entries, thread);
        let since = read
            .iter()
            .rposition(|e| is_compaction(&e.body))
            .map_or(0, |at| at + 1);
        refs.extend(
            read[since..]
                .iter()
                .filter(|e| matches!(e.body, Body::Message { .. } | Body::ToolResult { .. }))
                .map(|e| e.id()),
        );
    }
}
