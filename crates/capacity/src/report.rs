// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The result document (schema 1) and how it is written.

use std::path::Path;

use serde::Serialize;

/// What one run found, as the capacity driver reads it.
#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub schema: u32,
    pub tool: &'static str,
    pub profile: String,
    pub operation: String,
    /// The server loaded; none for a profile that connects to none.
    pub server: Option<String>,
    pub instances: usize,
    pub seconds: u64,
    /// The open loop's rate, turns a minute across the run; absent for a
    /// closed loop (and from a result of an older tool).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrival_rate_per_minute: Option<f64>,
    /// The turns each instance ran before the hold ended, when limited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turns_per_instance: Option<usize>,
    /// RFC 3339, UTC.
    pub started_at: String,
    pub ended_at: String,
    pub instance_results: Vec<InstanceResult>,
    pub totals: Totals,
}

/// How an instance ended the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Connected and alive for the whole duration.
    Held,
    /// The server refused to admit it (an admission answer, with its reason).
    Refused,
    /// Exited, crashed or lost its connection; `reason` says why.
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstanceResult {
    /// `i-<n>`, `n` being the instance's sign-in's place in name order.
    pub id: String,
    pub state: State,
    pub reason: Option<String>,
    pub connected: bool,
    pub accepted_turns: usize,
    pub completed_turns: usize,
    pub failed_turns: usize,
    pub turns: Vec<Turn>,
    pub process_tree: ProcessTree,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnStatus {
    Completed,
    Failed,
}

/// One accepted turn, listed once with an id unique in the run.
#[derive(Debug, Clone, Serialize)]
pub struct Turn {
    pub turn_id: String,
    pub status: TurnStatus,
    pub exit_code: Option<i32>,
    /// Absolute: where the turn's artifacts are, when it has any.
    pub artifact_dir: Option<String>,
    pub duration_ms: u64,
    pub reason: Option<String>,
}

/// What the instance's own processes used, measured from outside with sven's
/// process-tree measurement. Absent figures are `null` with the `reason`.
#[derive(Debug, Clone, Serialize)]
pub struct ProcessTree {
    pub available: bool,
    pub reason: Option<String>,
    /// CPU time summed over the samples (seconds).
    pub cpu_seconds: Option<f64>,
    /// `cpu_seconds` over the measured wall time: cores in use on average.
    pub cpu_fraction_mean: Option<f64>,
    pub memory_bytes_max: Option<u64>,
    pub samples: u64,
    /// What the instance's processes used in all, read from the kernel as
    /// each ended: exact where the samples are lower bounds.
    pub at_exit: AtExit,
}

impl ProcessTree {
    /// Nothing sampled, and why; `at_exit` is what the ended processes said.
    #[must_use]
    pub fn unavailable(reason: &str, samples: u64, at_exit: AtExit) -> Self {
        Self {
            available: false,
            reason: Some(reason.to_string()),
            cpu_seconds: None,
            cpu_fraction_mean: None,
            memory_bytes_max: None,
            samples,
            at_exit,
        }
    }
}

/// The exit accounting of an instance: each process the tool started for it
/// (its host, every turn) reports, as it ends, its own usage and that of
/// every descendant it reaped. The trees are disjoint, so the sum counts no
/// process twice, and a child that lived between two samples is in it.
#[derive(Debug, Clone, Serialize)]
pub struct AtExit {
    pub available: bool,
    pub reason: Option<String>,
    /// User and system CPU time of the ended trees (seconds).
    pub cpu_seconds: Option<f64>,
    /// The peak resident set of the largest single process of any of them.
    pub largest_process_memory_bytes: Option<u64>,
    /// How many processes the tool started for the instance ended.
    pub processes: u64,
}

impl AtExit {
    /// No total, and why.
    #[must_use]
    pub fn unavailable(reason: &str, processes: u64) -> Self {
        Self {
            available: false,
            reason: Some(reason.to_string()),
            cpu_seconds: None,
            largest_process_memory_bytes: None,
            processes,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    pub accepted_instances: usize,
    pub refused_instances: usize,
    pub failed_instances: usize,
    pub accepted_turns: usize,
    pub completed_turns: usize,
    pub failed_turns: usize,
}

impl Totals {
    #[must_use]
    pub fn of(results: &[InstanceResult]) -> Self {
        let count = |state| results.iter().filter(|r| r.state == state).count();
        Self {
            accepted_instances: results.len() - count(State::Refused),
            refused_instances: count(State::Refused),
            failed_instances: count(State::Failed),
            accepted_turns: results.iter().map(|r| r.accepted_turns).sum(),
            completed_turns: results.iter().map(|r| r.completed_turns).sum(),
            failed_turns: results.iter().map(|r| r.failed_turns).sum(),
        }
    }
}

/// Writes `report` to `path` whole or not at all: to a file beside it first,
/// then renamed over it, so a reader never sees half a document.
///
/// # Errors
///
/// The directory cannot be made or the file cannot be written.
pub fn write_atomic(path: &Path, report: &Report) -> std::io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?;
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut partial = name.to_os_string();
    partial.push(format!(".{}.partial", std::process::id()));
    let partial = dir.join(partial);
    let written = serde_json::to_vec_pretty(report)
        .map_err(std::io::Error::other)
        .and_then(|bytes| std::fs::write(&partial, bytes))
        .and_then(|()| std::fs::rename(&partial, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written
}
