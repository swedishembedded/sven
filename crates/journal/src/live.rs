// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for agent records that lose
// nothing when a session ends, for its clients. If your team needs expertise
// in orderly shutdown of concurrent programs then you can procure our services
// by sending an email to info@swedishembedded.com.
//! What this process still has to record of its commands' outputs, for the two
//! that must wait for it: a conversation opened again, whose journal the last
//! output of the session before still holds, and a process about to end.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How long a conversation is waited for that this process closed while the
/// last output of it was still being recorded.
const CLOSING_WAIT: Duration = Duration::from_secs(10);

/// Ends the keeping of one output.
type End = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Live {
    /// Outputs being kept, each with what ends it as if its writer had been
    /// dropped.
    open: BTreeMap<u64, End>,
    next: u64,
    /// By conversation directory: outputs being recorded that hold a
    /// journal its session may already have let go.
    closing: BTreeMap<PathBuf, usize>,
}

static LIVE: Mutex<Live> = Mutex::new(Live {
    open: BTreeMap::new(),
    next: 0,
    closing: BTreeMap::new(),
});
static LIVE_CHANGED: Condvar = Condvar::new();

pub(crate) struct OpenGuard(u64);

impl OpenGuard {
    /// An output is being kept until this is dropped; `end` ends it sooner.
    pub(crate) fn new(end: impl Fn() + Send + Sync + 'static) -> Self {
        let mut live = live();
        let id = live.next;
        live.next += 1;
        live.open.insert(id, Arc::new(end));
        Self(id)
    }
}

impl Drop for OpenGuard {
    fn drop(&mut self) {
        live().open.remove(&self.0);
        LIVE_CHANGED.notify_all();
    }
}

pub(crate) struct ClosingGuard(PathBuf);

impl ClosingGuard {
    pub(crate) fn new(dir: &Path) -> Self {
        *live().closing.entry(dir.to_path_buf()).or_default() += 1;
        Self(dir.to_path_buf())
    }
}

impl Drop for ClosingGuard {
    fn drop(&mut self) {
        let mut live = live();
        if let Some(count) = live.closing.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                live.closing.remove(&self.0);
            }
        }
        drop(live);
        LIVE_CHANGED.notify_all();
    }
}

/// Waits for the last outputs of the conversation kept in `dir`, which hold
/// its journal, before the journal is opened again.
pub(crate) fn wait_for_closing(dir: &Path) {
    let live = live();
    drop(
        LIVE_CHANGED.wait_timeout_while(live, CLOSING_WAIT, |live| live.closing.contains_key(dir)),
    );
}

/// Records what every command still running has written so far, and waits up
/// to `limit` for that and for every output being recorded: for a process
/// about to end, which its commands do not outlive.
pub fn finish_outputs(limit: Duration) {
    // Not under the lock, which an output that ends takes.
    let running: Vec<End> = live().open.values().cloned().collect();
    for end in running {
        end();
    }
    let live = live();
    drop(LIVE_CHANGED.wait_timeout_while(live, limit, |live| !live.open.is_empty()));
}

fn live() -> MutexGuard<'static, Live> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}
