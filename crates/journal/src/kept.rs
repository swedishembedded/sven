// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that keep the
// whole output of every command without filling memory or disk, for its
// clients. If your team needs expertise in durable capture of long-running
// programs then you can procure our services by sending an email to
// info@swedishembedded.com.
//! What was kept of a command's output, and its way to the entry that holds
//! it: with the call's result ([`KeptOutput::attach`]), whoever carries that.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use sven_vocab::{OutputCut, ResultRecord, WholeOutput};

use crate::spool::SpoolFile;

/// What was kept of a command's output.
pub(crate) struct Captured {
    pub(crate) text: CapturedText,
    /// Bytes the command wrote.
    pub(crate) total: u64,
    /// Bytes of them that `text` holds.
    pub(crate) kept: u64,
    /// Why it holds fewer than all.
    pub(crate) stopped: Option<String>,
}

pub(crate) enum CapturedText {
    Short(String),
    Spooled(SpoolFile),
}

impl Captured {
    pub(crate) fn short(bytes: &[u8]) -> Self {
        let len = bytes.len() as u64;
        Self {
            text: CapturedText::Short(String::from_utf8_lossy(bytes).into_owned()),
            total: len,
            kept: len,
            stopped: None,
        }
    }

    /// What an entry that holds `kept` bytes of it says it lacks.
    pub(crate) fn cut(&self, kept: u64) -> Option<OutputCut> {
        self.stopped.as_ref().map(|why| OutputCut {
            total_bytes: self.total,
            kept_bytes: kept,
            rest: why.clone(),
        })
    }
}

/// The whole output of a command that returned its result, once the last of
/// it is on disk. Whoever records the result takes it; dropped untaken, its
/// file goes with it.
#[derive(Default)]
pub struct KeptOutput {
    slot: Mutex<Slot>,
    ready: Condvar,
}

#[derive(Default)]
enum Slot {
    #[default]
    Pending,
    Ready(Option<Captured>),
}

impl KeptOutput {
    /// Has `record` carry this output to the journal.
    pub fn attach(self: Arc<Self>, record: &mut ResultRecord) {
        record.whole = Some(WholeOutput(self));
    }

    /// The output `record` carries.
    pub(crate) fn of(record: &ResultRecord) -> Option<Arc<Self>> {
        Arc::clone(&record.whole.as_ref()?.0).downcast().ok()
    }

    pub(crate) fn set(&self, output: Option<Captured>) {
        *lock(&self.slot) = Slot::Ready(output);
        self.ready.notify_all();
    }

    /// Waits until it is on disk: for the pieces in flight, the digest of
    /// what is not hashed yet and an `fsync`.
    pub(crate) fn wait(&self) {
        let slot = lock(&self.slot);
        drop(
            self.ready
                .wait_while(slot, |slot| matches!(slot, Slot::Pending)),
        );
    }

    /// Takes it, once; `None` when another record has it or it was lost.
    pub(crate) fn take(&self) -> Option<Captured> {
        match &mut *lock(&self.slot) {
            Slot::Ready(output) => output.take(),
            Slot::Pending => None,
        }
    }
}

/// Answers a slot with nothing should the worker end without an output.
pub(crate) struct Answer(pub(crate) Arc<KeptOutput>);

impl Drop for Answer {
    fn drop(&mut self) {
        if matches!(*lock(&self.0.slot), Slot::Pending) {
            self.0.set(None);
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
