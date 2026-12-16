// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//! Document workers: this binary started again as `sven document worker`,
//! confined, to parse and render a document someone else gave the session
//! (`ocr.isolate`; always in a hosted host).
//!
//! A worker gets nothing to work with but the document on its stdin: an
//! environment that holds only its thread count, no file it may write, read access only to its own
//! program's directory and what any program needs to start, no TCP at all,
//! and hard memory and CPU limits it sets on itself before it reads. The
//! kernel enforces the confinement before the worker's first instruction;
//! where it cannot (no Landlock, an old kernel, another system) no worker
//! starts, so a document is never read unconfined in its place.
//!
//! Swedish Embedded AB implements solutions for reading untrusted documents
//! in multi-tenant agent services for its clients. If your team needs
//! expertise in sandboxed document processing then you can procure our
//! services by sending an email to info@swedishembedded.com.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;

use sven_document::{WorkerProcess, WorkerSpawner};
use sven_tool_api::document_budget::DocumentBudget;
use sven_tools_exec::confine::CommandConfinement;

/// Address space a worker may use: a page rendered at the largest size is
/// under 200 MiB, the document itself is in memory once more.
pub const WORKER_MEMORY_MB: u64 = 1024;
/// Processor time a worker may use over its life; a worker is replaced
/// after `WorkerLimits::requests_per_worker` requests, long before an
/// ordinary document needs this.
pub const WORKER_CPU_SECONDS: u64 = 600;

/// Starts `program document worker` processes, confined.
pub struct ProcessWorkers {
    program: PathBuf,
    max_memory_mb: u64,
    max_cpu_seconds: u64,
    /// The host's document processing budget (`sven rc`): its worker memory
    /// lowers `max_memory_mb` for every worker started after it is set.
    budget: Option<Arc<DocumentBudget>>,
}

impl ProcessWorkers {
    /// Workers of this very binary.
    ///
    /// # Errors
    ///
    /// The binary cannot be found, or this kernel cannot confine a worker.
    pub fn of_this_program(max_memory_mb: u64, max_cpu_seconds: u64) -> Result<Self, String> {
        CommandConfinement::require_kernel_support()?;
        let program = std::env::current_exe()
            .map_err(|e| format!("this program cannot be found to start a document worker: {e}"))?;
        Ok(Self::new(program, max_memory_mb, max_cpu_seconds))
    }

    /// Workers of `program`, which must answer `document worker`.
    #[must_use]
    pub fn new(program: PathBuf, max_memory_mb: u64, max_cpu_seconds: u64) -> Self {
        Self {
            program,
            max_memory_mb,
            max_cpu_seconds,
            budget: None,
        }
    }

    /// Workers held to the host's document processing budget as well.
    #[must_use]
    pub fn with_budget(mut self, budget: Arc<DocumentBudget>) -> Self {
        self.budget = Some(budget);
        self
    }

    /// The memory, in MiB, a worker started now limits itself to: the
    /// host's own, lowered to the server's budget, never raised. It is the
    /// worker's own address-space limit (`setrlimit`), set before it reads.
    #[must_use]
    pub fn memory_mb(&self) -> u64 {
        self.budget.as_ref().map_or(self.max_memory_mb, |budget| {
            budget.worker_memory_within(self.max_memory_mb)
        })
    }

    fn confinement(&self) -> CommandConfinement {
        CommandConfinement {
            writable: Vec::new(),
            read_exec: self
                .program
                .parent()
                .map(std::path::Path::to_path_buf)
                .into_iter()
                .collect(),
            tmpdir: None,
            connect_ports: Vec::new(),
        }
    }
}

impl WorkerSpawner for ProcessWorkers {
    fn spawn(&self) -> std::io::Result<WorkerProcess> {
        let mut command = Command::new(&self.program);
        command
            .args(["document", "worker", "--max-memory-mb"])
            .arg(self.memory_mb().to_string())
            .arg("--max-cpu-seconds")
            .arg(self.max_cpu_seconds.to_string())
            .env_clear()
            // One thread: the text extractor would otherwise start one per
            // core, which neither fits the worker's memory limit nor is its
            // share of the machine; documents are read by several workers.
            .env("RAYON_NUM_THREADS", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Its rare complaint (it could not limit itself, a broken pipe)
            // goes to this process's log. Nothing is opened for it: a hosted
            // host may not open /dev/null for writing.
            .stderr(Stdio::inherit());
        self.confinement()
            .restrict(&mut command)
            .map_err(std::io::Error::other)?;
        WorkerProcess::from_child(command.spawn()?)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sven_tool_api::document_budget::DocumentBudget;

    use super::*;

    #[test]
    fn a_worker_started_now_takes_the_servers_memory_budget_when_it_is_lower() {
        let workers = ProcessWorkers::new("/bin/sven".into(), WORKER_MEMORY_MB, 600);
        assert_eq!(workers.memory_mb(), WORKER_MEMORY_MB);
        let budget = Arc::new(DocumentBudget::default());
        let workers = workers.with_budget(Arc::clone(&budget));
        // An older server (N-1) sets none: the host's own limit.
        assert_eq!(workers.memory_mb(), WORKER_MEMORY_MB);
        budget.set(Some(2), Some(256));
        assert_eq!(workers.memory_mb(), 256);
        // Never above the host's own.
        budget.set(Some(2), Some(4 * WORKER_MEMORY_MB));
        assert_eq!(workers.memory_mb(), WORKER_MEMORY_MB);
    }
}
