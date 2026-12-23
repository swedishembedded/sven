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

use crate::body::{Body, Content, Environment};
use crate::entry::{Entry, Writer, MAIN_THREAD};
use crate::fold::EventFold;
use crate::id::EntryId;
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
/// clone appends to the same file in one order. Appends do blocking file
/// I/O (each ends with an `fsync`): call them from a blocking context in
/// async code.
#[derive(Clone)]
pub struct Journal {
    shared: Arc<Mutex<Shared>>,
    thread: String,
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
            thread: MAIN_THREAD.to_string(),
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
            thread: thread.into(),
            ..self.clone()
        }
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
        let mut written = self
            .lock()
            .file
            .append(&self.thread, &self.writer, at, vec![body])?;
        Ok(written.remove(0))
    }

    /// Appends what `event` adds to the journal (often nothing: a delta).
    ///
    /// # Errors
    ///
    /// As [`JournalFile::append`].
    pub fn record_event(&self, event: &SessionEvent) -> std::io::Result<Vec<Entry>> {
        let mut shared = self.lock();
        let bodies = shared.fold.observe(event);
        if bodies.is_empty() {
            return Ok(Vec::new());
        }
        let at = (self.clock)();
        shared.file.append(&self.thread, &self.writer, at, bodies)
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

    /// The text `content` stands for, as kept.
    ///
    /// # Errors
    ///
    /// As [`JournalFile::content`].
    pub fn content(&self, content: &Content) -> std::io::Result<Option<String>> {
        self.lock().file.content(content)
    }
}
