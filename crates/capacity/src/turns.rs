// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for knowing how many agents a
// machine can host for its clients. If your team needs expertise in agent
// capacity testing then you can procure our services by sending an email to
// info@swedishembedded.com.
//! The turns an instance completes during the hold.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::AsyncWriteExt as _;
use tokio::process::Command;

use crate::meter::Meter;
use crate::os::Started;
use crate::report::TurnStatus;
use crate::task::Task;

/// How a turn ended.
#[derive(Debug, Clone)]
pub struct TurnOutcome {
    pub status: TurnStatus,
    pub exit_code: Option<i32>,
    /// Where the turn's artifacts are, when it has any.
    pub artifact_dir: Option<PathBuf>,
    pub reason: Option<String>,
}

impl TurnOutcome {
    #[must_use]
    pub fn completed(exit_code: i32, artifact_dir: Option<PathBuf>) -> Self {
        Self {
            status: TurnStatus::Completed,
            exit_code: Some(exit_code),
            artifact_dir,
            reason: None,
        }
    }

    #[must_use]
    pub fn failed(
        reason: impl Into<String>,
        exit_code: Option<i32>,
        artifact_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            status: TurnStatus::Failed,
            exit_code,
            artifact_dir,
            reason: Some(reason.into()),
        }
    }
}

/// A running instance, as a turn driver names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceRef {
    /// `i-<n>`.
    pub id: String,
    /// The name of the instance's sign-in file without its extension.
    pub login: String,
}

/// Sends a hosted agent a conversation's message and waits for its answer
/// (WK-006).
///
/// A hosted host takes a turn only from the server it is signed in to, as a
/// command on its command stream that the server sends when a person writes
/// in a conversation; nothing a client of that server holds can start one.
/// So the tool cannot send it: the server's own conversation interface can.
/// A caller that has such a driver (the self-test's scripted server does)
/// passes it to [`crate::run`]; without one, WK-006 is refused.
#[async_trait]
pub trait HostedTurns: Send + Sync {
    /// Sends one turn to `instance` and returns when it has ended, however it
    /// ended. `turn_id` is the id the turn is reported under.
    async fn run_turn(&self, instance: &InstanceRef, turn_id: &str) -> TurnOutcome;
}

/// What a local turn needs: the sven to run and where it keeps its own files.
pub struct LocalTurns {
    pub sven: PathBuf,
    pub task: Task,
    /// What the turn's `sven` is configured with beyond the task.
    pub surroundings: TurnSurroundings,
    /// Whether the turn leaves `tool-results.txt` ([`crate::tool_results`]).
    pub records_tool_results: bool,
}

/// What a headless turn is given beyond its task: the egress policy that
/// confines it to a stub web, an MCP configuration.
#[derive(Debug, Clone, Default)]
pub struct TurnSurroundings {
    /// `sven --allow-host <host> --egress-proxy <url>`: the only host it may
    /// fetch from, through the stub that serves it.
    pub stub_web: Option<(String, String)>,
    /// `sven --config <file>`.
    pub config: Option<PathBuf>,
}

impl LocalTurns {
    /// Runs the task once as headless `sven` with the mock provider, in a
    /// fresh copy of the task's repository at `workspace` (a directory of
    /// the turn's own, which is its artifact directory), with `home` as its
    /// home so no two turns share a configuration or a kept session.
    pub async fn run(
        &self,
        workspace: &Path,
        home: &Path,
        log: &Path,
        meter: &Meter,
    ) -> TurnOutcome {
        if let Err(reason) = self.task.prepare(workspace).await {
            return TurnOutcome::failed(reason, None, Some(workspace.to_path_buf()));
        }
        match self.start(workspace, home, log).await {
            Ok(child) => {
                let mut started = Started::new(child);
                let process = TurnProcess::of(started.child_mut(), meter);
                let waited = started.wait().await;
                drop(process);
                if let Some(usage) = started.take_usage() {
                    meter.ended(usage);
                }
                if self.records_tool_results {
                    let record = crate::tool_results::of_run(
                        &std::fs::read_to_string(log).unwrap_or_default(),
                        &std::fs::read_to_string(requests_of(log)).unwrap_or_default(),
                    );
                    if let Err(e) =
                        std::fs::write(workspace.join(crate::tool_results::FILE), record)
                    {
                        return TurnOutcome::failed(
                            format!("recording the tool results: {e}"),
                            None,
                            Some(workspace.to_path_buf()),
                        );
                    }
                }
                match waited {
                    Ok(status) if status.success() => {
                        TurnOutcome::completed(0, Some(workspace.to_path_buf()))
                    }
                    Ok(status) => TurnOutcome::failed(
                        format!("sven ended with {status}: {}", tail(log)),
                        status.code(),
                        Some(workspace.to_path_buf()),
                    ),
                    Err(e) => TurnOutcome::failed(
                        format!("waiting for sven: {e}"),
                        None,
                        Some(workspace.to_path_buf()),
                    ),
                }
            }
            Err(reason) => TurnOutcome::failed(reason, None, Some(workspace.to_path_buf())),
        }
    }

    /// The turn's script: the task's, with the mock model asked to record
    /// its requests ([`requests_of`]) when the turn records its tool results.
    /// A sub-agent is a process of its own that reads the same script from
    /// the environment, so its requests are recorded too.
    fn script_of(&self, log: &Path) -> Result<PathBuf, String> {
        if !self.records_tool_results {
            return Ok(self.task.mock_responses.clone());
        }
        let script = std::fs::read_to_string(&self.task.mock_responses)
            .map_err(|e| format!("the script {}: {e}", self.task.mock_responses.display()))?;
        let derived = log.with_extension("script.yaml");
        let requests = serde_json::to_string(&requests_of(log).display().to_string())
            .map_err(|e| e.to_string())?;
        std::fs::write(&derived, format!("request_log: {requests}\n{script}"))
            .map_err(|e| format!("the turn's script {}: {e}", derived.display()))?;
        Ok(derived)
    }

    async fn start(
        &self,
        workspace: &Path,
        home: &Path,
        log: &Path,
    ) -> Result<tokio::process::Child, String> {
        let script = self.script_of(log)?;
        let log = std::fs::File::create(log)
            .map_err(|e| format!("the turn's log {}: {e}", log.display()))?;
        let mut command = Command::new(&self.sven);
        if let Some((host, proxy)) = &self.surroundings.stub_web {
            command.args(["--allow-host", host, "--egress-proxy", proxy]);
        }
        if let Some(config) = &self.surroundings.config {
            command.arg("--config").arg(config);
        }
        command
            .args(["--headless", "--model", "mock"])
            .current_dir(workspace)
            .env("HOME", home)
            .env("SVEN_MOCK_RESPONSES", &script)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(log);
        crate::os::contain(&mut command);
        let mut child = command
            .spawn()
            .map_err(|e| format!("starting {}: {e}", self.sven.display()))?;
        // The prompt is the whole of standard input; closing it ends the prompt.
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(self.task.prompt.as_bytes())
                .await
                .map_err(|e| format!("sending the prompt: {e}"))?;
        }
        Ok(child)
    }
}

/// Where the mock model of the turn whose standard error is `log` records the
/// requests it is sent (every process of the turn appends to it).
fn requests_of(log: &Path) -> PathBuf {
    log.with_extension("requests.jsonl")
}

/// A running turn's process group, measured while it runs. Whatever is left
/// of the group when the turn is over (it ended, or was cut off, interrupted
/// or lost its host) is stopped, so no turn's processes outlive it.
struct TurnProcess<'a> {
    pid: u32,
    meter: &'a Meter,
}

impl<'a> TurnProcess<'a> {
    fn of(child: &tokio::process::Child, meter: &'a Meter) -> Self {
        let pid = child.id().unwrap_or(0);
        meter.add_turn(pid);
        Self { pid, meter }
    }
}

impl Drop for TurnProcess<'_> {
    fn drop(&mut self) {
        crate::os::kill_group(self.pid);
        self.meter.remove_turn(self.pid);
    }
}

/// The last lines of a turn's log, for the reason a turn failed.
fn tail(log: &Path) -> String {
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().take(3).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

/// Where turns come from for a profile.
#[derive(Clone)]
pub enum Source {
    /// Instances only hold a connection.
    None,
    /// Headless mock-model turns of a task.
    Local(Arc<LocalTurns>),
    /// Turns the server sends to hosted agents.
    Hosted(Arc<dyn HostedTurns>),
}
