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

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use sven_vocab::SessionEvent;

use crate::body::{Body, Content, ContextCause, Environment};
use crate::chat::thread_entries;
use crate::entry::{Entry, Writer, MAIN_THREAD};
use crate::fold::{EventFold, Folded};
use crate::id::EntryId;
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
    writer: Writer,
    clock: Clock,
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
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared {
                file: JournalFile::open(root, conversation)?,
                fold: EventFold::default(),
            })),
            thread: Arc::new(Mutex::new(MAIN_THREAD.to_string())),
            writer,
            clock: Arc::new(system_clock),
        })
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

    /// A handle that writes to `thread` of the same conversation.
    #[must_use]
    pub fn on_thread(&self, thread: impl Into<String>) -> Self {
        Self {
            thread: Arc::new(Mutex::new(thread.into())),
            ..self.clone()
        }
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
    /// calls and tool results, as the thread reads them, its parent's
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
        let conversational: Vec<&Entry> = thread_entries(&entries, &parent, 0)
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

    /// Appends one entry.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record(&self, body: Body) -> std::io::Result<Entry> {
        let at = (self.clock)();
        let mut shared = self.lock();
        // Read under the journal's lock: a fork moves the thread under it.
        let thread = self.thread();
        let mut written = shared.file.append(&thread, &self.writer, at, vec![body])?;
        Ok(written.remove(0))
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
        let mut shared = self.lock();
        let thread = self.thread();
        let mut folded = shared.fold.observe(event, &thread);
        if folded.is_empty() {
            return Ok(Vec::new());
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
            written.extend(
                shared
                    .file
                    .append(&first.thread, &self.writer, at, bodies)?,
            );
        }
        Ok(written)
    }

    /// Whether `event` adds anything to the journal, without recording it:
    /// lets an async caller skip a blocking hop for a delta.
    #[must_use]
    pub fn journals(event: &SessionEvent) -> bool {
        !EventFold::is_live_only(event)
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
    let read = thread_entries(entries, thread, 0);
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
