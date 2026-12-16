// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! Measuring each instance's own processes from outside, with sven's own
//! process-tree measurement ([`sven_remote::process_tree`]): the host's tree
//! and, while one runs, the tree of its turn. One reading of `/proc` serves
//! every instance of a tick.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sven_control::activity::ProcessResources;
use sven_remote::process_tree::{ProcessTable, Sampler};

use crate::report::ProcessTree;

/// How often the instances are measured while they are held.
pub const EVERY: Duration = Duration::from_secs(1);

/// What one instance's measurement keeps between samples.
pub struct Meter {
    host_pid: AtomicU32,
    /// The processes whose trees are the instance's running turns (several
    /// at once under an open loop).
    turn_pids: Mutex<Vec<u32>>,
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    host: Option<(u32, Sampler, Instant)>,
    turns: std::collections::HashMap<u32, Option<(u32, Sampler, Instant)>>,
    first: Option<Instant>,
    last: Option<Instant>,
    cpu_seconds: f64,
    memory_max: u64,
    samples: u64,
    unavailable: Option<String>,
}

impl Meter {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            host_pid: AtomicU32::new(0),
            turn_pids: Mutex::default(),
            kept: Mutex::default(),
        })
    }

    /// The process whose tree is the instance's host; 0 when it has ended.
    pub fn set_host(&self, pid: u32) {
        self.host_pid.store(pid, Ordering::SeqCst);
    }

    /// A turn of the instance runs as the tree of `pid`.
    pub fn add_turn(&self, pid: u32) {
        self.turn_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(pid);
    }

    /// The turn that ran as `pid` has ended.
    pub fn remove_turn(&self, pid: u32) {
        self.turn_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|p| *p != pid);
    }

    /// Measures the instance in `table`, read just now.
    pub fn sample(&self, table: &Result<ProcessTable, &'static str>) {
        let mut guard = self
            .kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let kept: &mut Kept = &mut guard;
        let now = Instant::now();
        let table = match table {
            Ok(table) => table,
            Err(reason) => {
                kept.unavailable
                    .get_or_insert_with(|| (*reason).to_string());
                return;
            }
        };
        let turn_pids = self
            .turn_pids
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        // A sampler per running turn, kept with its process.
        kept.turns.retain(|pid, _| turn_pids.contains(pid));
        let mut seen = vec![measure(
            &mut kept.host,
            self.host_pid.load(Ordering::SeqCst),
            table,
            now,
        )];
        for pid in turn_pids {
            seen.push(measure(kept.turns.entry(pid).or_default(), pid, table, now));
        }
        let mut memory = 0;
        let mut measured = false;
        for slot in seen {
            match slot {
                Slot::Idle => {}
                Slot::Measured {
                    cpu_seconds,
                    memory_bytes,
                } => {
                    kept.cpu_seconds += cpu_seconds;
                    memory += memory_bytes;
                    measured = true;
                }
                // A process that ended between ticks is not a failure to measure.
                Slot::Unavailable(reason) if reason == "unreadable" => {}
                Slot::Unavailable(reason) => {
                    kept.unavailable.get_or_insert(reason);
                }
            }
        }
        if measured {
            kept.first.get_or_insert(now);
            kept.last = Some(now);
            kept.memory_max = kept.memory_max.max(memory);
            kept.samples += 1;
        }
    }

    /// What the samples add up to.
    #[must_use]
    pub fn result(&self) -> ProcessTree {
        let kept = self
            .kept
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(reason) = &kept.unavailable {
            return ProcessTree::unavailable(reason, kept.samples);
        }
        if kept.samples == 0 {
            return ProcessTree::unavailable("never_measured", 0);
        }
        let wall = match (kept.first, kept.last) {
            (Some(first), Some(last)) => last.duration_since(first).as_secs_f64(),
            _ => 0.0,
        };
        ProcessTree {
            available: true,
            reason: None,
            cpu_seconds: Some(kept.cpu_seconds),
            cpu_fraction_mean: Some(if wall > 0.0 {
                kept.cpu_seconds / wall
            } else {
                0.0
            }),
            memory_bytes_max: Some(kept.memory_max),
            samples: kept.samples,
        }
    }
}

/// What one process tree of an instance showed in one sample.
enum Slot {
    /// No such process runs (none was started, or it has ended).
    Idle,
    Measured {
        cpu_seconds: f64,
        memory_bytes: u64,
    },
    Unavailable(String),
}

/// Measures the tree of `pid` in `table`, with the sampler kept in `slot` for
/// that process (a new process starts a new sampler).
fn measure(
    slot: &mut Option<(u32, Sampler, Instant)>,
    pid: u32,
    table: &ProcessTable,
    now: Instant,
) -> Slot {
    if pid == 0 {
        return Slot::Idle;
    }
    if !matches!(slot, Some((known, _, _)) if *known == pid) {
        *slot = Some((pid, Sampler::of_process(pid), now));
    }
    let Some((_, sampler, before)) = slot else {
        return Slot::Idle;
    };
    match sampler.sample_in(table) {
        ProcessResources::Available {
            cpu_millicores,
            memory_bytes,
            ..
        } => {
            let cpu_seconds =
                cpu_millicores as f64 / 1000.0 * now.duration_since(*before).as_secs_f64();
            *before = now;
            Slot::Measured {
                cpu_seconds,
                memory_bytes,
            }
        }
        ProcessResources::Unavailable { reason } => Slot::Unavailable(reason),
    }
}

/// Measures every instance once, from one reading of the processes.
pub fn sample_all(meters: &[Arc<Meter>]) {
    let table = ProcessTable::read();
    for meter in meters {
        meter.sample(&table);
    }
}
